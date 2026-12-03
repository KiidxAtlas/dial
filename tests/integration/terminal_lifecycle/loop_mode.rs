use super::{Session, occurrences, poll, process};
use crate::cli_print::{Server, text};
use anyhow::{Context, Result, ensure};
use dial::config::paths::Layout;
use dial::storage::session::Session as Journal;
use serde_json::Value;
use std::{
    io,
    time::{Duration, Instant},
};

fn deadline() -> Instant {
    Instant::now() + Duration::from_secs(5)
}

fn see(terminal: &mut Session, message: &str) -> Result<()> {
    terminal.until(message, |bytes| occurrences(bytes, message.as_bytes()) > 0)
}

fn exit(terminal: &mut Session) -> Result<()> {
    terminal.write(b"/exit\r", deadline())?;
    let end = deadline();
    loop {
        terminal.drain(end)?;
        if process::exited(&terminal.child)? {
            return Ok(());
        }
        poll(&terminal.master, libc::POLLIN, end).context("waiting for /exit")?;
    }
}

fn user_prompts(rows: &[Value]) -> Vec<&str> {
    rows.iter()
        .filter(|row| row["role"] == "user")
        .filter_map(|row| row["content"].as_str())
        .collect()
}

fn assert_no_extra_send(terminal: &mut Session, provider: &Server, count: usize) -> Result<()> {
    // A time guard is necessary to check that a due iteration *doesn't* happen. Keep pumping
    // the PTY so a full output buffer cannot give a false pass.
    let end = Instant::now() + Duration::from_millis(1200);
    loop {
        terminal.drain(deadline())?;
        ensure!(
            provider.requests.lock().len() == count,
            "unexpected provider request"
        );
        ensure!(
            !process::exited(&terminal.child)?,
            "terminal exited during quiet window"
        );
        match poll(&terminal.master, libc::POLLIN, end) {
            Err(error) if error.kind() == io::ErrorKind::TimedOut => {
                ensure!(
                    provider.requests.lock().len() == count,
                    "unexpected provider request"
                );
                return Ok(());
            }
            status => status?,
        }
    }
}

#[test]
fn bounded_count_stops_after_two_settled_sends() -> Result<()> {
    let provider = Server::new(vec![
        text("First pass completed."),
        text("Second pass completed."),
    ]);
    let mut terminal = Session::start(&provider.url)?;
    super::wait_for_pty_screen(&mut terminal, "ready composer", |s| {
        s.contains("What are we building?")
    })?;
    terminal.write(b"/loop 2 Run the bounded pass.\r", deadline())?;
    see(&mut terminal, "Second pass completed.")?;
    see(&mut terminal, "Loop limit reached.")?;
    assert_no_extra_send(&mut terminal, &provider, 2)?;
    exit(&mut terminal)?;

    let expected = ["Run the bounded pass.", "Run the bounded pass."];
    let requests = provider.requests.lock();
    ensure!(requests.len() == expected.len());
    for (index, request) in requests.iter().enumerate() {
        let messages = request["messages"]
            .as_array()
            .context("provider messages")?;
        // The engine can append session-mode notices as provider-facing user rows.
        // Match the fixture prompts in order without requiring an internal notice format.
        let prompts: Vec<_> = user_prompts(messages)
            .into_iter()
            .filter(|prompt| expected.contains(prompt))
            .collect();
        ensure!(
            prompts == expected[..=index],
            "incorrect prompt history for provider request {index}: {prompts:?}"
        );
    }
    let root = terminal._root.path();
    let layout = Layout::with_user_dir(&root.join("project"), root.join("private"))?;
    let journals = Journal::list_by_activity(&layout, 2)?;
    ensure!(journals.len() == 1);
    ensure!(user_prompts(&Journal::read(&journals[0].path)?.messages()) == expected);
    Ok(())
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn interrupted_run_does_not_repeat() -> Result<()> {
    let provider = Server::new(vec![serde_json::json!({"wait_for_interrupt":true})]);
    let mut terminal = Session::start(&provider.url)?;
    super::wait_for_pty_screen(&mut terminal, "ready composer", |s| {
        s.contains("What are we building?")
    })?;
    terminal.write(b"/loop 3 Hold this pass for cancellation.\r", deadline())?;
    terminal.until("first provider request", |_| {
        provider.requests.lock().len() == 1
    })?;
    terminal.write(b"\x03", deadline())?;
    super::wait_for_pty_screen(&mut terminal, "idle composer after Ctrl-C", |s| {
        s.contains("Ask anything, or describe what to build")
    })?;
    provider.release_stalled_response();
    assert_no_extra_send(&mut terminal, &provider, 1)?;
    exit(&mut terminal)
}
