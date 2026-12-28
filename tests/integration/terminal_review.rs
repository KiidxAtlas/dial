//! Same user journey on Unix PTY and Windows ConPTY; each adapter owns terminal I/O.
#![cfg(any(unix, windows))]

use super::cli_print::{Server, call, text};
use anyhow::{Result, ensure};
use serde_json::json;
use std::{fs, path::Path};

pub(super) trait Terminal {
    fn input(&mut self, bytes: &[u8]) -> Result<()>;
    fn screen(&mut self, label: &str, predicate: impl Fn(&str) -> bool) -> Result<()>;
}

const FILE: &str = "notes 日本語.txt";
const ORIGINAL: &[u8] = b"one\r\ntwo\r\n";
const UPDATED: &str = "updated\n";
const DENIED: &str = "Denied turn finished.";
const APPROVED: &str = "Approved turn finished.";

pub(super) fn provider() -> Server {
    Server::new(vec![
        call(
            "write",
            json!({"path":FILE,"content":"must not be written"}),
        ),
        text(DENIED),
        call("read", json!({"path":FILE})),
        call("write", json!({"path":FILE,"content":UPDATED})),
        text(APPROVED),
    ])
}

// Answer keys in a freshly painted modal are held back by the terminal's 350 ms
// type-ahead guard. Use this only after the expected modal is on screen.
fn answer(terminal: &mut impl Terminal, bytes: &[u8]) -> Result<()> {
    std::thread::sleep(std::time::Duration::from_millis(400));
    terminal.input(bytes)
}

pub(super) fn check_history(project: &Path, home: &Path) -> Result<()> {
    use dial::{config::paths::Layout, storage::session::Session};
    let layout = Layout::with_user_dir(project, home.to_path_buf())?;
    let journals = Session::list_by_activity(&layout, 2)?;
    ensure!(
        journals.len() == 1,
        "expected one conversation after restore"
    );
    let saved = Session::read(&journals[0].path)?.messages();
    for reply in [DENIED, APPROVED] {
        ensure!(
            saved
                .iter()
                .filter(|m| m["role"] == "assistant" && m["content"] == reply)
                .count()
                == 1,
            "reply missing or duplicated after restore: {reply}"
        );
    }
    Ok(())
}

pub(super) fn exercise(terminal: &mut impl Terminal, project: &Path) -> Result<()> {
    let file = project.join(FILE);
    fs::write(&file, ORIGINAL)?;
    // After an unchecked edit the empty input offers the next prompt instead of the placeholder.
    let idle = |screen: &str| {
        screen.contains("Ask anything") || screen.contains("Run the tests that cover these changes")
    };
    terminal.input(b"Deny the fixture edit\r")?;
    terminal.screen("denied edit approval", |s| s.contains("Allow once"))?;
    ensure!(fs::read(&file)? == ORIGINAL, "write ran before denial");
    terminal.input(b"\x1b")?;
    terminal.screen("reply after denial", |s| s.contains(DENIED) && idle(s))?;
    ensure!(fs::read(&file)? == ORIGINAL, "denied write changed bytes");

    terminal.input(b"Approve the fixture edit\r")?;
    terminal.screen("allowed edit approval", |s| s.contains("Allow once"))?;
    ensure!(fs::read(&file)? == ORIGINAL, "write ran before approval");
    answer(terminal, b"y")?;
    terminal.screen("reply after approval", |s| s.contains(APPROVED) && idle(s))?;
    ensure!(
        fs::read(&file)? == UPDATED.as_bytes(),
        "approved write did not match"
    );

    terminal.input(b"/review\r")?;
    terminal.screen("review entry point", |s| s.contains("Keep / revert files"))?;
    answer(terminal, b"f")?;
    terminal.screen("checkpointed file", |s| {
        s.contains(FILE) && s.contains("Filter writers")
    })?;
    answer(terminal, b"\r")?;
    terminal.screen("file diff", |s| {
        s.contains("-one") && s.contains("+updated") && s.contains("Revert file")
    })?;
    answer(terminal, b"r")?;
    terminal.screen("restore confirmation", |s| s.contains("Revert file?"))?;
    answer(terminal, b"r")?;
    terminal.screen("return to file list", |s| s.contains("Filter writers"))?;
    ensure!(
        fs::read(&file)? == ORIGINAL,
        "restore did not recover original CRLF bytes"
    );
    terminal.input(b"\x1b")?;
    terminal.screen("returned to chat with restore receipt", |s| {
        s.contains("Restored only the selected file") && idle(s)
    })?;
    Ok(())
}
