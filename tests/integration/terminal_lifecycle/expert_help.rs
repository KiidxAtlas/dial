use super::{Session, wait_for_pty_screen};
use anyhow::{Result, ensure};
use std::time::{Duration, Instant};

#[test]
fn private_help_keeps_expert_workflows_explicit() -> Result<()> {
    let provider = crate::cli_print::Server::new(vec![]);
    let mut terminal = Session::start(&provider.url)?;
    let deadline = || Instant::now() + Duration::from_secs(10);
    wait_for_pty_screen(&mut terminal, "ready composer", |s| {
        s.contains("What are we building?")
    })?;
    terminal.write(b"/help\r", deadline())?;
    wait_for_pty_screen(&mut terminal, "primary help", |s| {
        s.contains("Find an action:") && !s.contains("/loop [status|stop|count|duration]")
    })?;
    terminal.write(b"\x1b", deadline())?;
    wait_for_pty_screen(&mut terminal, "closed actions", |s| {
        !s.contains("Find an action:")
    })?;
    terminal.write(b"/help loop\r", deadline())?;
    wait_for_pty_screen(&mut terminal, "explicit expert help", |s| {
        s.contains("/loop [status|stop|count|duration]")
    })?;
    terminal.write(b"/help goal\r", deadline())?;
    wait_for_pty_screen(&mut terminal, "consolidated goal help", |s| {
        s.contains("guided <idea>") && s.contains("contract <task>")
    })?;
    ensure!(
        provider.requests.lock().is_empty(),
        "browsing help must not start inference"
    );
    Ok(())
}
