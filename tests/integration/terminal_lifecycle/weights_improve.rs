use super::*;
use crate::cli_print::{Server, call, text};
use dial::config::paths::Layout;
use dial::storage::session::{Session as Journal, SessionMeta};
use serde_json::json;
use std::path::Path;

const GOAL: &str = "Reduce repetition in fixture lists";
const REPLY: &str = "Finished the fixture without editing any weights.";
const EARLIER: &str = "Earlier goal in this project";

fn checkpoint_fixture(root: &Path) -> Result<()> {
    let model = root.join("project/fixture-model");
    std::fs::create_dir(&model)?;
    // Target selection checks the layout only. The scripted driver never opens this placeholder.
    std::fs::write(model.join("config.json"), "{}")?;
    std::fs::write(model.join("model.safetensors"), "not model weights")?;
    Ok(())
}

fn assert_request(provider: &Server, resumed: bool) -> Result<()> {
    let requests = provider.requests.lock();
    ensure!(
        requests.len() == 2,
        "expected startup and tool-load follow-up, got {} inference requests",
        requests.len()
    );
    let request = &requests[0];
    ensure!(request["model"] == "scripted");
    let messages = request["messages"].to_string();
    ensure!(messages.contains(EARLIER) == resumed);
    ensure!(messages.matches(GOAL).count() == 1);
    ensure!(
        messages.contains("model_weights"),
        "missing weight playbook"
    );
    ensure!(
        requests[1]["tools"].as_array().is_some_and(|tools| tools
            .iter()
            .any(|tool| tool["function"]["name"] == "model_weights")),
        "the controller could not load the enabled weight tool"
    );
    Ok(())
}

#[test]
fn weights_improve_opens_exact_project_session_and_preserves_print() -> Result<()> {
    for (flag, selector) in [
        (None, "--resume"),
        (None, "--fork"),
        (None, "--no-session"),
        (Some("--print"), "--resume"),
    ] {
        let provider = Server::new(vec![
            call("tools", json!({"action":"load","names":["model_weights"]})),
            text(REPLY),
        ]);
        let mut session_id = String::new();
        let saved = flag.is_none();
        let mut terminal = Session::start_with_authority(
            Path::new(env!("CARGO_BIN_EXE_dial")),
            &provider.url,
            if saved {
                FixtureAuthority::Saved
            } else {
                FixtureAuthority::Private
            },
            "[assistance]\nlean_local = false\n[weights]\nmodel = 'fixture-model'\n",
            &[],
            |root, cmd| {
                checkpoint_fixture(root)?;
                if saved {
                    saved_settings(root, &provider.url)?;
                }
                let layout = Layout::with_user_dir(&root.join("project"), root.join("private"))?;
                if selector != "--no-session" {
                    let mut journal = Journal::create(
                        &layout,
                        SessionMeta {
                            model: "scripted".into(),
                        },
                    )?;
                    journal.append(json!({"role":"user","content":EARLIER}))?;
                    session_id = journal.id().to_owned();
                }
                cmd.args(flag).arg(selector);
                if selector != "--no-session" {
                    cmd.arg(&session_id);
                }
                cmd.args(["dev", "weights", "improve", GOAL]);
                Ok(())
            },
        )?;
        let home = terminal._root.path().join("private");
        let descriptor = home.join("rpc-service.json");
        terminal
            .until("scripted weight-improvement reply", |bytes| {
                occurrences(bytes, REPLY.as_bytes()) > 0
            })
            .with_context(|| {
                format!(
                    "flag={flag:?}, selector={selector}, PTY tail: {}",
                    String::from_utf8_lossy(
                        &terminal.output[terminal.output.len().saturating_sub(2000)..]
                    )
                )
            })?;
        ensure!(!descriptor.exists(), "private chat started a broker");
        if flag != Some("--print") {
            terminal.write(b"/exit\r", Instant::now() + Duration::from_secs(5))?;
        }
        terminal.reap_with_pty_drain("weight-improvement terminal", Duration::from_secs(10))?;
        assert_request(&provider, selector != "--no-session")
            .with_context(|| format!("flag={flag:?}, selector={selector}"))?;
        let layout = Layout::with_user_dir(&terminal._root.path().join("project"), home.clone())?;
        if selector == "--no-session" {
            ensure!(Journal::list_by_activity(&layout, usize::MAX)?.is_empty());
            continue;
        }
        let source =
            Journal::find_exact(&layout, &session_id)?.context("missing source session")?;
        let source_history = std::fs::read_to_string(&source.path)?;
        if selector == "--fork" {
            ensure!(!source_history.contains(GOAL) && !source_history.contains(REPLY));
            let sessions = Journal::list_by_activity(&layout, usize::MAX)?;
            ensure!(
                sessions.len() == 2,
                "fork must create exactly one new journal"
            );
            let fork = sessions
                .iter()
                .find(|session| session.id != session_id)
                .context("missing fork session")?;
            let history = std::fs::read_to_string(&fork.path)?;
            ensure!(history.contains(GOAL) && history.contains(REPLY));
        } else {
            ensure!(source_history.contains(GOAL) && source_history.contains(REPLY));
        }
        let settings = std::fs::read_to_string(home.join("config.toml"))?;
        ensure!(settings.contains("integrations = []"));
    }
    Ok(())
}

fn saved_settings(root: &Path, endpoint: &str) -> Result<String> {
    let path = root.join("private/config.toml");
    let saved = format!(
        "model = 'scripted'\n{}\n[endpoint]\nbase_url = '{}'\n",
        std::fs::read_to_string(&path)?,
        endpoint
    );
    std::fs::write(path, &saved)?;
    Ok(saved)
}
