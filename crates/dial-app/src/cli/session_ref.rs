//! How every command names a saved session: `latest`, an id prefix, or its title.

use super::out::{self, Column, Fit, Role, Style};
use crate::config::paths::Layout;
use crate::storage::session::{Session, SessionInfo, latest_conversation};
use crate::ui::session_picker::age;
use crate::ui::text::one_line;
use anyhow::{Result, bail};

/// The one session `wanted` names, in this project or (with `all`) in every project. An id prefix
/// wins over a title, and an exact title over a partial one. Ambiguity is an error, never a guess.
pub fn resolve(layout: &Layout, all: bool, wanted: &str) -> Result<SessionInfo> {
    let wanted = wanted.trim();
    let scope = if all { "" } else { " in this project" };
    if wanted.is_empty() {
        bail!("name a session by id, title or `latest`; `dial sessions` lists them");
    }
    if !all && wanted != "latest" {
        // Parses only journals whose file name matches.
        let found = Session::find_prefix(layout, wanted)?;
        if !found.is_empty() {
            return one(wanted, found.iter()).cloned();
        }
    }
    let mut sessions = if all {
        Session::list_all(layout, usize::MAX)?
    } else {
        Session::list_by_activity(layout, usize::MAX)?
    };
    sessions.sort_by(|a, b| b.updated.cmp(&a.updated));
    match select(&sessions, wanted)? {
        Some(found) => Ok(found.clone()),
        None if wanted == "latest" => {
            bail!("no saved conversation{scope} yet; run `dial` to start one")
        }
        None => bail!("no session{scope} matches {wanted:?}; run `dial sessions` to list them"),
    }
}

/// Like [`resolve`], but a missing name offers the recent conversations when there is a terminal to
/// choose on.
pub fn resolve_or_pick(layout: &Layout, all: bool, wanted: Option<&str>) -> Result<SessionInfo> {
    if let Some(wanted) = wanted {
        return resolve(layout, all, wanted);
    }
    if !out::can_ask() {
        // The same error a blank name gives: scripts must say which session they mean.
        return resolve(layout, all, "");
    }
    let mut sessions = if all {
        Session::list_all(layout, usize::MAX)?
    } else {
        Session::list_by_activity(layout, usize::MAX)?
    };
    sessions.retain(SessionInfo::is_conversation);
    sessions.sort_by(|a, b| b.updated.cmp(&a.updated));
    sessions.truncate(PICK_LIMIT);
    if sessions.is_empty() {
        return resolve(layout, all, "latest");
    }
    let rows: Vec<[String; 3]> = sessions
        .iter()
        .enumerate()
        .map(|(i, s)| {
            [
                (i + 1).to_string(),
                age(&s.updated),
                one_line(if s.title.trim().is_empty() {
                    "(untitled)"
                } else {
                    &s.title
                }),
            ]
        })
        .collect();
    const COLUMNS: [Column; 3] = [
        Column::new("#").right().role(Role::Accent),
        Column::new("UPDATED").role(Role::Muted),
        Column::new("TITLE").fit(Fit::Start(16)),
    ];
    eprint!("{}", out::table(&Style::stderr(), &COLUMNS, &rows));
    let answer = out::ask("Session number, id or title (Enter cancels): ")?;
    match picked(&answer, &sessions) {
        Pick::Cancelled => bail!("no session chosen"),
        Pick::Listed(session) => Ok(session.clone()),
        Pick::Named(name) => resolve(layout, all, name),
    }
}

/// How many recent conversations the picker lists. Older ones can still be named.
const PICK_LIMIT: usize = 15;

#[derive(Debug)]
enum Pick<'a> {
    Cancelled,
    Listed(&'a SessionInfo),
    Named(&'a str),
}

/// A listed row number wins; anything else is a name, so a numeric id prefix still works.
fn picked<'a>(answer: &'a str, sessions: &'a [SessionInfo]) -> Pick<'a> {
    let answer = answer.trim();
    if answer.is_empty() {
        return Pick::Cancelled;
    }
    answer
        .parse::<usize>()
        .ok()
        .and_then(|n| sessions.get(n.checked_sub(1)?))
        .map_or(Pick::Named(answer), Pick::Listed)
}

/// `sessions` is newest first.
fn select<'a>(sessions: &'a [SessionInfo], wanted: &str) -> Result<Option<&'a SessionInfo>> {
    if wanted == "latest" {
        return Ok(latest_conversation(sessions));
    }
    let title = wanted.to_lowercase();
    let tests: [&dyn Fn(&SessionInfo) -> bool; 3] = [
        &|s| s.id.starts_with(wanted),
        &|s| s.title.trim().to_lowercase() == title,
        &|s| s.title.to_lowercase().contains(&title),
    ];
    for test in tests {
        let found: Vec<_> = sessions.iter().filter(|s| test(s)).collect();
        if !found.is_empty() {
            return one(wanted, found.into_iter()).map(Some);
        }
    }
    Ok(None)
}

fn one<'a>(
    wanted: &str,
    mut found: impl ExactSizeIterator<Item = &'a SessionInfo>,
) -> Result<&'a SessionInfo> {
    let total = found.len();
    let (Some(first), second) = (found.next(), found.next()) else {
        bail!("no session matches {wanted:?}");
    };
    if let Some(second) = second {
        bail!(
            "{wanted:?} matches {total} sessions, including {} ({}) and {} ({}); use a longer id",
            first.id,
            first.title,
            second.id,
            second.title
        );
    }
    Ok(first)
}

#[cfg(test)]
mod tests;
