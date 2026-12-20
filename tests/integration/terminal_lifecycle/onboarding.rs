//! Private terminal first launch through a real PTY, with no prior Dial state or live provider.
use super::{FixtureAuthority, Session, occurrences};
use crate::cli_print::{Server, text};
use anyhow::{Context, Result, ensure};
use dial::{config::paths::Layout, storage::session::Session as Journal};
use std::time::{Duration, Instant};

const WELCOME: &[u8] = "Welcome to dial · where should the model run?".as_bytes();
const INPUT_TIMEOUT: Duration = Duration::from_secs(5);
fn start(provider: &Server, saved_approval: Option<&str>, flags: &[&str]) -> Result<Session> {
    let root = tempfile::tempdir()?;
    for name in ["home", "private", "project", "tmp", "cache", "config"] {
        std::fs::create_dir(root.path().join(name))?;
    }
    if let Some(approval) = saved_approval {
        std::fs::write(
            root.path().join("private/config.toml"),
            format!("approval = '{approval}'\n"),
        )?;
    }
    let (child, master, slave, original) = Session::launch_binary(
        std::path::Path::new(env!("CARGO_BIN_EXE_dial")),
        root.path(),
        "",
        FixtureAuthority::Saved,
        |command| {
            command.env("LM_STUDIO_BASE_URL", &provider.url).args(flags);
            for variable in [
                "OLLAMA_BASE_URL",
                "MLX_SERVE_BASE_URL",
                "LLAMA_CPP_BASE_URL",
                "DOCKER_MODEL_RUNNER_BASE_URL",
                "OSAURUS_BASE_URL",
                "KOBOLDCPP_BASE_URL",
                "XINFERENCE_BASE_URL",
                "MUSE_INFERENCE_BASE_URL",
            ] {
                command.env(variable, "http://127.0.0.1:0/v1");
            }
            Ok(())
        },
    )?;
    Ok(Session {
        child,
        child_reaped: false,
        master,
        slave,
        original,
        output: Vec::new(),
        answered: 0,
        _root: root,
    })
}

fn wait_for(terminal: &mut Session, text: &[u8], since: usize) -> Result<()> {
    let label = String::from_utf8_lossy(text);
    terminal
        .until(&label, |bytes| occurrences(&bytes[since..], text) > 0)
        .with_context(|| {
            let tail = terminal.output.len().saturating_sub(6000).max(since);
            format!(
                "PTY tail: {:?}",
                String::from_utf8_lossy(&terminal.output[tail..])
            )
        })
}

fn press(terminal: &mut Session, keys: &[u8]) -> Result<()> {
    terminal.write(keys, Instant::now() + INPUT_TIMEOUT)
}

fn choose(terminal: &mut Session, key: &[u8]) -> Result<()> {
    // The PTY can receive the welcome text before the presenter finishes painting and
    // starts its 350 ms type-ahead fence. Leave margin after seeing those bytes.
    std::thread::sleep(Duration::from_millis(600));
    press(terminal, key)
}

fn finish(mut terminal: Session) -> Result<()> {
    press(&mut terminal, b"/exit\r")?;
    terminal.reap_with_pty_drain("private terminal", INPUT_TIMEOUT)?;
    ensure!(
        terminal
            .child
            .try_wait()?
            .is_some_and(|status| status.success())
    );
    let root = terminal._root.path();
    let private = root.join("private");
    let layout = Layout::with_user_dir(&root.join("project"), private)?;
    ensure!(Journal::list_by_activity(&layout, 4)?.len() == 1);
    Ok(())
}

#[test]
fn empty_home_can_defer_setup_without_inference() -> Result<()> {
    let provider = Server::with_catalog(Vec::new(), Some("unselected-model"));
    // Cover the explicit Skip choice, Esc, and both explicit approval sources.
    let cases = [
        (b"s".as_slice(), None, &[][..], "Edit freely", Some("write")),
        (
            b"\x1b".as_slice(),
            None,
            &[][..],
            "Edit freely",
            Some("write"),
        ),
        (
            b"\x1b".as_slice(),
            Some("ask"),
            &[][..],
            "Ask first",
            Some("ask"),
        ),
        (
            b"\x1b".as_slice(),
            None,
            &["--approval", "auto"][..],
            "Full auto",
            None,
        ),
    ];
    for (defer, saved, flags, effective, expected_saved) in cases {
        let mut terminal = start(&provider, saved, flags)?;
        wait_for(&mut terminal, WELCOME, 0)?;
        ensure!(provider.requests.lock().is_empty());
        choose(&mut terminal, defer)?;
        wait_for(&mut terminal, b"No model selected.", 0).with_context(|| {
            format!("deferring setup with {defer:?}, saved={saved:?}, flags={flags:?}")
        })?;
        press(&mut terminal, b"/status\r")?;
        super::wait_for_pty_screen(&mut terminal, "status and approval mode", |screen| {
            screen.contains("EXTENSIONS") && screen.contains(effective)
        })?;
        let approval = terminal._root.path().join("private/config.toml");
        match expected_saved {
            Some(expected) => {
                let saved = std::fs::read_to_string(approval)?.parse::<toml::Table>()?;
                ensure!(saved.get("approval").and_then(toml::Value::as_str) == Some(expected));
            }
            None => ensure!(!approval.exists(), "launch approval must not be saved"),
        }
        ensure!(provider.requests.lock().is_empty());
        finish(terminal)?;
    }
    Ok(())
}

#[test]
fn empty_home_local_selection_waits_for_a_prompt() -> Result<()> {
    let provider =
        Server::with_catalog(vec![text("Onboarding reply.")], Some("onboarding-fixture"));
    let mut terminal = start(&provider, None, &[])?;
    wait_for(&mut terminal, WELCOME, 0)?;
    ensure!(provider.requests.lock().is_empty());
    choose(&mut terminal, b"l")?;
    wait_for(&mut terminal, b"onboarding-fixture", 0)?;
    ensure!(provider.requests.lock().is_empty());
    // The machine may also advertise Apple's on-device model. Select only our fixture.
    press(&mut terminal, b"onboarding-fixture")?;
    super::wait_for_pty_screen(&mut terminal, "selected scripted model", |screen| {
        screen.contains("Selected: lm-studio/onboarding-fixture")
    })?;
    press(&mut terminal, b"\r")?;
    super::wait_for_pty_screen(
        &mut terminal,
        "ready composer after model selection",
        |screen| screen.contains("What are we building?") && screen.contains("onboarding-fixture"),
    )?;
    press(&mut terminal, b"Send only after I press Enter.")?;
    super::wait_for_pty_screen(&mut terminal, "unsent draft", |screen| {
        screen.contains("Send only after I press Enter.")
    })?;
    ensure!(
        matches!(
            provider.wait_for_request(Duration::from_millis(350)),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        ),
        "selecting a model and typing a draft must not start inference"
    );
    press(&mut terminal, b"\r")?;
    super::wait_for_pty_screen(
        &mut terminal,
        "onboarding reply and idle composer",
        |screen| {
            screen.contains("Onboarding reply.")
                && screen.contains("Ask anything, or describe what to build")
        },
    )?;
    {
        let requests = provider.requests.lock();
        ensure!(requests.len() == 1);
        ensure!(
            requests[0]["messages"]
                .to_string()
                .contains("Send only after I press Enter.")
        );
    }
    finish(terminal)
}
