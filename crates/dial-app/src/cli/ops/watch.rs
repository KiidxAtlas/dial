//! A private, session-scoped live feed and the side pane that follows it. In a terminal the pane is
//! the tabbed dashboard in [`pane`]; with `--once` or redirected output it prints the feed.
use crate::config::paths::Layout;
use crate::platform::{atomic, fs as platform_fs, procinfo::ProcId};
use crate::ui::{
    images::{ImageProtocol, Thumbnail},
    text,
    theme::Theme,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    fs::OpenOptions,
    io::{BufRead, BufReader, IsTerminal, Write},
    path::{Path, PathBuf},
    time::Duration,
};

pub(crate) mod attachment;
mod pane;
pub(crate) mod state;
const MAX_EVENT: usize = 128 * 1024;
const MAX_FEED: u64 = 16 * 1024 * 1024;

#[derive(Debug, Clone, clap::Args)]
pub struct WatchArgs {
    /// Session id prefix, title or `latest` (the newest one with a live feed).
    #[arg(default_value = "latest")]
    pub session: String,
    /// Print the recorded feed and exit instead of following it.
    #[arg(long)]
    pub once: bool,
    /// Follow only the private event feed; do not read dashboard state or queue requests.
    #[arg(long)]
    pub feed_only: bool,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum Event {
    Text { title: String, body: String },
    Image { label: String, file: String },
}

/// The directory follows the session, not the shell's initial session ID.
pub(crate) fn directory(layout: &Layout, session: &str) -> Result<PathBuf> {
    ensure!(
        !session.is_empty()
            && session.len() <= 128
            && session
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'),
        "invalid live-feed session ID"
    );
    Ok(layout.state_dir.join("live").join(session))
}

/// Why a live feed could not be opened, in the user's terms: an unknown session, a session that
/// never ran `/watch`, or (for anything else) the underlying error.
fn missing_feed(layout: &Layout, session: &str, error: std::io::Error) -> anyhow::Error {
    if error.kind() != std::io::ErrorKind::NotFound {
        return anyhow::Error::new(error).context("cannot open the live feed");
    }
    let known = crate::storage::session::Session::find_prefix(layout, session)
        .is_ok_and(|matches| !matches.is_empty());
    if known {
        anyhow::anyhow!("session {session} has no live feed yet; run /watch in that session first")
    } else {
        anyhow::anyhow!(
            "no session {session:?} in this project; `dial sessions` lists ids (the full id is shown by /watch)"
        )
    }
}

fn image_name(file: &str) -> bool {
    file.strip_suffix(".image")
        .is_some_and(|hash| hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
}

pub(crate) fn enabled(layout: &Layout, session: &str) -> bool {
    directory(layout, session).is_ok_and(|dir| {
        dir.join("events.jsonl")
            .symlink_metadata()
            .is_ok_and(|entry| entry.is_file())
    })
}

/// The most recently active session with a feed: `latest` skips sessions nothing can be read from.
fn latest_feed(layout: &Layout) -> Result<String> {
    let mut sessions = crate::storage::session::Session::list_by_activity(layout, usize::MAX)?;
    sessions.sort_by(|a, b| b.updated.cmp(&a.updated));
    sessions
        .into_iter()
        .map(|session| session.id)
        .find(|id| enabled(layout, id))
        .context("no session in this project has a live feed; run /watch in a session first")
}

/// Explicit opt-in. Other publishers must never create a feed implicitly.
pub(crate) fn enable(layout: &Layout, session: &str) -> Result<()> {
    append(layout, session, true, Event::Text {
        title: "Dial live feed".into(),
        body: "Edits, reviews, screenshots and turn results appear here. Language-server advisories are not verification.".into(),
    })
}

pub(crate) fn turn_outcome(
    layout: &Layout,
    session: &str,
    outcome: crate::agent::TurnOutcome,
) -> Result<()> {
    text_event(
        layout,
        session,
        if outcome == crate::agent::TurnOutcome::Answered {
            "Reply delivered"
        } else {
            "Turn finished"
        },
        outcome.label().to_owned(),
    )
}

pub(crate) fn text_event(layout: &Layout, session: &str, title: &str, body: String) -> Result<()> {
    if !enabled(layout, session) {
        return Ok(());
    }
    append(
        layout,
        session,
        false,
        Event::Text {
            title: title.into(),
            body,
        },
    )
}

/// Human-readable preview only: changed paths come from execution facts, never prose.
pub(crate) fn tool_result(
    layout: &Layout,
    session: &str,
    name: &str,
    output: &crate::runtime::tool_output::ToolOutput,
) -> Result<()> {
    if !enabled(layout, session) {
        return Ok(());
    }
    let errors = crate::tools::code::lsp::new_errors_in(&output.text);
    if output.execution.changed_paths.is_empty() && errors.is_none() {
        return Ok(());
    }
    let paths = output
        .execution
        .changed_paths
        .iter()
        .map(|p| p.display().to_string())
        .collect::<Vec<_>>()
        .join("\n");
    let mut body = format!(
        "{paths}\n{}",
        dial_core::text::truncate_bytes_with(&output.text, 12 * 1024, "\n[preview truncated]")
    );
    if let Some((count, lines)) = errors {
        body.push_str(&format!(
            "\nLSP advisory, not verification: {count} new error(s)\n{}",
            lines.join("\n")
        ));
    }
    text_event(
        layout,
        session,
        &format!(
            "{name} · {} changed path(s)",
            output.execution.changed_paths.len()
        ),
        body,
    )
}

fn append(layout: &Layout, session: &str, enable: bool, event: Event) -> Result<()> {
    let dir = directory(layout, session)?;
    if enable {
        atomic::private_dir(&dir)?;
    } else {
        atomic::validate_private_path(&dir)?;
    }
    let path = dir.join("events.jsonl");
    let file = match platform_fs::open_nofollow_nonblocking(OpenOptions::new().append(true), &path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound && enable => {
            platform_fs::open_owner_only(OpenOptions::new().append(true).create_new(true), &path)?
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    atomic::check_file(&file)?;
    std::fs::File::lock(&file)?;
    ensure!(
        file.metadata()?.len() < MAX_FEED,
        "live feed reached its 16 MiB limit"
    );
    let event = match event {
        Event::Text { title, body } => Event::Text {
            title: dial_core::text::truncate_bytes_with(&title, 1024, "\n[preview truncated]"),
            body: dial_core::text::truncate_bytes_with(&body, 16 * 1024, "\n[preview truncated]"),
        },
        Event::Image { label, file } => Event::Image {
            label: dial_core::text::truncate_bytes_with(&label, 1024, "\n[preview truncated]"),
            file,
        },
    };
    let mut bytes = serde_json::to_vec(&event)?;
    ensure!(bytes.len() < MAX_EVENT, "live-feed event exceeds 128 KiB");
    bytes.push(b'\n');
    ensure!(
        file.metadata()?.len() + bytes.len() as u64 <= MAX_FEED,
        "live feed reached its 16 MiB limit"
    );
    (&file).write_all(&bytes)?;
    Ok(())
}

pub(crate) fn attached(layout: &Layout, session: &str) -> bool {
    let Ok(dir) = directory(layout, session) else {
        return false;
    };
    atomic::read_private(&dir.join("viewer.json"))
        .ok()
        .flatten()
        .and_then(|bytes| serde_json::from_slice::<ProcId>(&bytes).ok())
        .is_some_and(|id| id.alive())
}

pub(crate) fn image(layout: &Layout, session: &str, reference: &serde_json::Value) -> Result<()> {
    if !enabled(layout, session) {
        return Ok(());
    }
    let (bytes, _) = crate::llm::images::verified_bytes(reference)?;
    let sha = reference["sha256"]
        .as_str()
        .context("image has no identity")?;
    ensure!(
        sha.len() == 64 && sha.bytes().all(|b| b.is_ascii_hexdigit()),
        "invalid image identity"
    );
    let dir = directory(layout, session)?;
    atomic::validate_private_path(&dir)?;
    let used = std::fs::read_dir(&dir)?.try_fold(0_u64, |total, entry| -> Result<u64> {
        let entry = entry?;
        Ok(total
            + if image_name(&entry.file_name().to_string_lossy()) {
                entry.metadata()?.len()
            } else {
                0
            })
    })?;
    ensure!(
        used + bytes.len() as u64 <= 64 * 1024 * 1024,
        "live screenshots reached their 64 MiB limit"
    );
    let file = format!("{sha}.image");
    atomic::write_private(&dir.join(&file), &bytes)?;
    append(
        layout,
        session,
        false,
        Event::Image {
            label: reference["path"].as_str().unwrap_or("Screenshot").into(),
            file,
        },
    )
}

/// A feed image after its name and content hash are checked against the file on disk.
fn load_image(dir: &Path, file: &str, label: &str, native: bool) -> Result<Thumbnail> {
    ensure!(image_name(file), "invalid live image path");
    let bytes = atomic::read_private(&dir.join(file))?.context("live image is missing")?;
    ensure!(
        file == format!("{}.image", dial_core::sha256_hex(&bytes)),
        "live image identity mismatch"
    );
    Thumbnail::from_bytes(label, &bytes, native)
}

/// Called on the existing image worker so file publication never blocks terminal input.
/// An attached watch pane replaces the inline preview unless `keep_inline` is set (generated
/// images always stay in the chat and are only mirrored to the pane).
pub(crate) fn preview_image(
    layout: &Layout,
    session: &str,
    reference: &serde_json::Value,
    native: bool,
    keep_inline: bool,
) -> Result<(Option<Thumbnail>, Option<String>)> {
    let thumbnail = Thumbnail::load_with_native(reference, native)?;
    let mut warning = None;
    if enabled(layout, session) {
        match image(layout, session, reference) {
            Ok(()) if !keep_inline && attached(layout, session) => return Ok((None, None)),
            Ok(()) => {}
            Err(error) if keep_inline => {
                warning = Some(format!("Could not send image to the watch pane: {error:#}"))
            }
            Err(error) => {
                warning = Some(format!(
                    "Could not send screenshot; keeping inline preview: {error:#}"
                ))
            }
        }
    }
    Ok((Some(thumbnail), warning))
}

/// Attach to a running session of this project.
pub fn attach(layout: &Layout, wanted: &str) -> Result<i32> {
    use crate::storage::session::Session;
    let info = &crate::cli::session_ref::resolve(layout, false, wanted)?;
    ensure!(
        Session::open_elsewhere(&info.path),
        "session {} is not running; continue it with `dial sessions resume {}`",
        info.id,
        info.id
    );
    ensure!(
        std::io::stdout().is_terminal(),
        "Session attachment requires a terminal"
    );
    let endpoint = attachment::Endpoint::lookup(layout, &info.id)?;
    pane::run(
        layout,
        &info.id,
        &directory(layout, &info.id)?,
        &mut std::io::empty(),
        Some((info, endpoint)),
        pane::View::Legacy,
    )
}

pub fn run(layout: &Layout, mut args: WatchArgs) -> Result<i32> {
    // A feed can outlive its journal, so an exact feed id needs no saved session.
    if args.session == "latest" {
        args.session = latest_feed(layout)?;
    } else if !enabled(layout, &args.session) {
        args.session = crate::cli::session_ref::resolve(layout, false, &args.session)?.id;
    }
    let dir = directory(layout, &args.session)?;
    atomic::validate_private_path(&dir)?;
    let file = platform_fs::open_nofollow_nonblocking(
        OpenOptions::new().read(true),
        &dir.join("events.jsonl"),
    )
    .map_err(|error| missing_feed(layout, &args.session, error))?;
    atomic::check_file(&file)?;
    let terminal = std::io::stdout().is_terminal();
    let view = if args.feed_only {
        pane::View::Feed
    } else {
        pane::View::Legacy
    };
    if !args.once && terminal && matches!(view, pane::View::Legacy) {
        let id = ProcId::current().context("cannot identify watcher process")?;
        atomic::write_private(&dir.join("viewer.json"), &serde_json::to_vec(&id)?)?;
    }
    let protocol = terminal.then(ImageProtocol::detect).flatten();
    let mut reader = BufReader::new(file);
    if !args.once && terminal {
        return pane::run(layout, &args.session, &dir, &mut reader, None, view);
    }
    let mut pending = Vec::new();
    let mut out = std::io::stdout().lock();
    loop {
        let Some(event) = next_event(&mut reader, &mut pending)? else {
            if args.once {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
            continue;
        };
        let width = crossterm::terminal::size().map_or(80, |(w, _)| w);
        match event {
            Event::Text { title, body } => {
                writeln!(out, "\n{}", text::one_line(&title))?;
                for line in text::sanitize(&body).lines() {
                    let color = if line.starts_with('+') {
                        "\x1b[32m"
                    } else if line.starts_with('-') {
                        "\x1b[31m"
                    } else {
                        ""
                    };
                    if terminal {
                        writeln!(out, "{color}{line}\x1b[0m")?;
                    } else {
                        writeln!(out, "{line}")?;
                    }
                }
            }
            Event::Image { label, file } => {
                let thumbnail = load_image(&dir, &file, &label, protocol.is_some())?;
                writeln!(out, "\n{}", text::one_line(&label))?;
                let height = crossterm::terminal::size()
                    .map_or(24, |(_, h)| h)
                    .saturating_sub(3);
                if let Some((native, protocol)) =
                    protocol.and_then(|p| thumbnail.native_fitted(width, height).map(|n| (n, p)))
                {
                    let mut encoded = "\n".repeat(native.rows());
                    native.write_ansi(&mut encoded, protocol);
                    writeln!(out, "{encoded}")?;
                } else if terminal {
                    for row in
                        crate::ui::term::rows_to_ansi(&thumbnail.rows(width, &Theme::dark()), width)
                    {
                        writeln!(out, "{row}")?;
                    }
                } else {
                    writeln!(
                        out,
                        "[image {}x{}]",
                        thumbnail.dimensions().0,
                        thumbnail.dimensions().1
                    )?;
                }
            }
        }
        out.flush()?;
    }
    ensure!(pending.is_empty(), "incomplete live-feed event");
    Ok(0)
}

fn next_event(reader: &mut impl BufRead, pending: &mut Vec<u8>) -> Result<Option<Event>> {
    loop {
        let available = match reader.fill_buf() {
            Ok(available) => available,
            // A failed read consumes nothing, so the next poll retries at the same offset.
            Err(error) if append_in_progress(&error) => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        if available.is_empty() {
            return Ok(None);
        }
        let end = available
            .iter()
            .position(|b| *b == b'\n')
            .map(|n| n + 1)
            .unwrap_or(available.len());
        ensure!(
            pending.len() + end <= MAX_EVENT,
            "oversized live-feed event"
        );
        pending.extend_from_slice(&available[..end]);
        reader.consume(end);
        if pending.last() == Some(&b'\n') {
            let event = serde_json::from_slice(pending).context("invalid live-feed event")?;
            pending.clear();
            return Ok(Some(event));
        }
    }
}

/// [`append`] holds `File::lock` while writing. On Windows that lock is a mandatory byte-range
/// lock, so a concurrent read fails with `ERROR_LOCK_VIOLATION` instead of waiting; the watcher
/// must treat it as "nothing new yet" rather than closing the pane.
fn append_in_progress(error: &std::io::Error) -> bool {
    const ERROR_LOCK_VIOLATION: i32 = 33;
    cfg!(windows) && error.raw_os_error() == Some(ERROR_LOCK_VIOLATION)
}

#[cfg(test)]
mod tests;
