//! Native RPC session administration served by the controller: `list_sessions`, `session_messages`,
//! `delete_session` and `pin_session`. They read or remove journals of the launched project only
//! and never touch the active session, so they stay available while a turn runs. Opening and
//! resuming sessions remain actor work (`resume`, `new_session`, `fork_session`).
pub(in crate::rpc) mod transcript_export;

use super::{coded, decode_params, invalid};
use crate::config::paths::Layout;
use crate::storage::{session::Session, session_pins};
use anyhow::Result;
use dial_protocol::ErrorCode;
use serde_json::{Value, json};

/// One page of this project's sessions in picker order (pinned first, then latest activity).
/// Empty sessions (no user request) are omitted unless `include_empty` is true.
pub(in crate::rpc) fn list(
    layout: &Layout,
    current: Option<&str>,
    params: &Value,
) -> Result<Value> {
    if !(params.is_null() || params.is_object()) {
        return Err(invalid("params must be an object"));
    }
    let offset = match params.get("offset").filter(|value| !value.is_null()) {
        Some(value) => usize::try_from(
            value
                .as_u64()
                .ok_or_else(|| invalid("offset must be an unsigned integer"))?,
        )
        .map_err(|_| invalid("session offset cannot be represented on this platform"))?,
        None => 0,
    };
    let limit = match params.get("limit").filter(|value| !value.is_null()) {
        Some(value) => value
            .as_u64()
            .ok_or_else(|| invalid("limit must be an unsigned integer"))?,
        None => super::MESSAGES_PAGE_DEFAULT,
    }
    .clamp(1, super::MESSAGES_PAGE_MAX) as usize;
    let include_empty = match params.get("include_empty").filter(|value| !value.is_null()) {
        Some(value) => value
            .as_bool()
            .ok_or_else(|| invalid("include_empty must be a boolean"))?,
        None => false,
    };
    let query = match params.get("query") {
        Some(value) => value
            .as_str()
            .ok_or_else(|| invalid("query must be a string"))?,
        None => "",
    };
    let tree = match params.get("tree") {
        Some(value) => value
            .as_bool()
            .ok_or_else(|| invalid("tree must be a boolean"))?,
        None => false,
    };
    if query.len() > 4096 || (tree && !query.trim().is_empty()) {
        return Err(invalid(
            "query must be at most 4096 bytes and is not supported in tree order",
        ));
    }
    use crate::ui::session_picker::{search_rank, search_text, tree_order};
    let pinned = session_pins::load_for_listing(&layout.user_dir);
    let mut sessions = Session::list_by_activity(layout, usize::MAX)?;
    sessions.retain(|session| {
        tree || include_empty || session.is_conversation() || Some(session.id.as_str()) == current
    });
    let mut sessions = session_pins::sort_pinned_first(sessions, &pinned, |s| &s.id);
    let order = if tree {
        tree_order(&sessions)
    } else {
        if !query.trim().is_empty() {
            let mut matched: Vec<_> = sessions
                .into_iter()
                .filter_map(|session| {
                    let rank = search_rank(query, &session.title, &search_text(&session))?;
                    Some((rank, session))
                })
                .collect();
            matched.sort_by_key(|(rank, _)| *rank);
            sessions = matched.into_iter().map(|(_, session)| session).collect();
        }
        (0..sessions.len()).map(|index| (index, 0)).collect()
    };
    if offset > sessions.len() {
        return Err(invalid("session offset is past the end"));
    }
    let end = offset + limit.min(sessions.len() - offset);
    let page: Vec<Value> = order[offset..end]
        .iter()
        .map(|&(index, depth)| {
            let s = &sessions[index];
            let mut row = json!({
                "session_id": s.id,
                "title": s.title,
                "started": s.started,
                "updated": s.journal_updated_at,
                "journal_updated_at": s.journal_updated_at,
                "last_conversation_activity": s.updated,
                "messages": s.messages,
                "user_messages": s.user_messages,
                "model": s.model,
                "parent_id": s.parent_id,
                "first_message": s.first_message,
                "last_message": s.last_message,
                "last_answer": s.last_answer,
                "pinned": pinned.contains(&s.id),
                "current": Some(s.id.as_str()) == current,
                "open_elsewhere": Some(s.id.as_str()) != current && Session::open_elsewhere(&s.path),
            });
            if tree {
                row["depth"] = json!(depth);
            }
            row
        })
        .collect();
    Ok(json!({
        "sessions": page,
        "offset": offset,
        "total": sessions.len(),
        "next_offset": (end < sessions.len()).then_some(end),
    }))
}

/// Read-only history window, run through the controller's bounded read jobs.
pub(in crate::rpc) fn search(layout: &Layout, params: &Value) -> Result<Value> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Params {
        query: String,
        limit: Option<usize>,
    }
    if params.get("limit").is_some_and(Value::is_null) {
        return Err(invalid("limit must be an integer in 1..=1000"));
    }
    let params: Params = decode_params(params)?;
    let query = params.query.trim();
    if query.is_empty() || query.len() > 4096 {
        return Err(invalid(
            "query must contain 1..=4096 UTF-8 bytes after trimming",
        ));
    }
    let limit = params.limit.unwrap_or(50);
    if !(1..=1000).contains(&limit) {
        return Err(invalid("limit must be an integer in 1..=1000"));
    }
    let mut hits = Session::search(layout, query, limit + 1)
        .map_err(|error| coded(ErrorCode::Failed, format!("{error:#}")))?;
    let has_more = hits.len() > limit;
    hits.truncate(limit);
    let titles = Session::search_titles(layout, &hits);
    let hits: Vec<Value> = hits
        .into_iter()
        .map(|hit| {
            let title = titles.get(&hit.session_id).map_or("", String::as_str);
            json!({"session_id": hit.session_id, "entry_id": hit.entry_id,
            "role": hit.role, "snippet": hit.snippet, "preview": hit.preview,
            "when": hit.when, "title": title})
        })
        .collect();
    Ok(json!({"query": query, "limit": limit, "hits": hits, "has_more": has_more}))
}

/// Resolve before routing a tab, using the same whole-project lookup as native resume.
pub(in crate::rpc) fn unique_prefix(
    layout: &Layout,
    prefix: &str,
) -> Result<crate::storage::session::SessionInfo> {
    if prefix.is_empty() {
        return Err(invalid("session id prefix must not be empty"));
    }
    let mut found = Session::find_prefix(layout, prefix)?.into_iter();
    let first = found.next().ok_or_else(|| {
        coded(
            ErrorCode::NotFound,
            "session id not found in launched project",
        )
    })?;
    if found.next().is_some() {
        return Err(invalid("session id prefix is ambiguous; use a longer id"));
    }
    Ok(first)
}

pub(in crate::rpc) fn resolve(layout: &Layout, params: &Value) -> Result<Value> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Params {
        prefix: String,
    }
    let Params { prefix } = decode_params(params)?;
    Ok(json!({"session_id": unique_prefix(layout, &prefix)?.id}))
}

/// The one journal of this project whose id is exactly `wanted`.
pub(in crate::rpc) fn find(
    layout: &Layout,
    wanted: &str,
) -> Result<crate::storage::session::SessionInfo> {
    if wanted.is_empty() {
        return Err(invalid("session_id must not be empty"));
    }
    exact_match(Session::find_exact(layout, wanted))
}

fn exact_match<T>(found: Result<Option<T>>) -> Result<T> {
    found
        .map_err(|error| coded(ErrorCode::Failed, format!("{error:#}")))?
        .ok_or_else(|| {
            coded(
                ErrorCode::NotFound,
                "session id not found in launched project",
            )
        })
}

/// Never switch the active session or start a writer for a diagnostic.
pub(in crate::rpc) fn diagnostic(layout: &Layout, params: &Value) -> Result<Value> {
    use crate::storage::dump::{DumpKind, write_dump};
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Params {
        session_id: String,
        action: String,
    }
    let Params { session_id, action } = decode_params(params)?;
    let info = find(layout, &session_id)?;
    let kind = match action.as_str() {
        "trace" => {
            let url = crate::stats::trace_url(&layout.user_dir, &info.path)?;
            return Ok(json!({"session_id":session_id,"url":url}));
        }
        "anonymize" => {
            let dir = tempfile::Builder::new().prefix("dial-anon-").tempdir()?;
            let message = crate::cli::anonymize::write_copy(&info.path, dir.path())?;
            let path = dir.keep();
            return Ok(json!({"session_id":session_id,"path":path,"message":message}));
        }
        "dump" => None,
        "dump_all" => Some(DumpKind::All),
        "dump_anon" => Some(DumpKind::Anon),
        _ => return Err(invalid("unknown session diagnostic")),
    };
    let (path, message) = write_dump(layout, &Session::read(&info.path)?, kind)?;
    Ok(json!({"session_id":session_id,"path":path,"message":message}))
}

/// The saved conversation of one session of this project, read without resuming it or taking its
/// writer lock, so a client can show it at once (also while another writer holds it).
pub(in crate::rpc) fn messages(layout: &Layout, params: &Value) -> Result<Value> {
    let wanted = params["session_id"]
        .as_str()
        .ok_or_else(|| invalid("session_messages requires params.session_id"))?;
    if wanted.is_empty() {
        return Err(invalid("session_id must not be empty"));
    }
    let session = exact_match(Session::read_exact(layout, wanted))?;
    if params["recent"] == true {
        return Ok(recent_preview(wanted, session.recent_client_messages(80)));
    }
    bounded_preview(
        wanted,
        session.client_messages(),
        super::live_snapshot::MAX_RECOVERY_SNAPSHOT_BYTES,
    )
}

// Desktop asks for this optional preview before resume. A too-large reply must not tear down
// the transport that is about to load the actual conversation via recovery_snapshot/messages_page.
fn bounded_preview(id: &str, messages: Vec<Value>, limit: usize) -> Result<Value> {
    super::live_snapshot::bounded(json!({"session_id": id, "messages": messages}), limit)
        .map_err(|_| coded(ErrorCode::Refused, "Session preview exceeds the response budget; resume the session to load paged history"))
}

/// A bounded read-only preview. Oversized records don't crowd out nearby readable rows.
fn recent_preview<'a>(
    id: &str,
    newest_first: impl Iterator<Item = std::borrow::Cow<'a, Value>>,
) -> Value {
    use std::io::{self, Write};
    struct Budget(usize);
    impl Write for Budget {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0 = self
                .0
                .checked_sub(bytes.len())
                .ok_or_else(|| io::Error::other("preview budget"))?;
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    let mut rows = Vec::new();
    let mut remaining = 120 * 1024usize;
    for row in newest_first {
        let Some(limit) = remaining.checked_sub(1) else {
            break;
        };
        let mut budget = Budget(limit);
        if serde_json::to_writer(&mut budget, row.as_ref()).is_ok() {
            remaining = budget.0;
            rows.push(row.into_owned());
        }
    }
    rows.reverse();
    json!({"session_id": id, "messages": rows})
}

/// Deletes another session of this project: its journal, stream supplement, side thread, pin and
/// the unsent input a terminal saved for it. The active session is refused, and so is a journal
/// another writer holds.
///
/// A session whose journal is already gone is still cleaned up: files an earlier delete could not
/// remove are removed now and reported as `deleted: true`, or as `failed` while they still cannot
/// be removed. With `missing_ok: true` a session confirmed absent by the exact lookup, with
/// nothing left behind, reports `deleted: false` instead of `not_found`; every other failure,
/// including an unreadable journal, is still an error. Without it, absence stays `not_found`.
pub(in crate::rpc) fn delete(
    layout: &Layout,
    current: Option<&str>,
    params: &Value,
) -> Result<Value> {
    let wanted = params["session_id"]
        .as_str()
        .ok_or_else(|| invalid("delete_session requires params.session_id"))?;
    let missing_ok = match params.get("missing_ok").filter(|value| !value.is_null()) {
        Some(value) => value
            .as_bool()
            .ok_or_else(|| invalid("missing_ok must be a boolean"))?,
        None => false,
    };
    if Some(wanted) == current {
        return Err(invalid(
            "cannot delete the active session; switch to another session first",
        ));
    }
    let failed = |error: anyhow::Error| coded(ErrorCode::Failed, format!("{error:#}"));
    let info = match find(layout, wanted) {
        Ok(info) => info,
        Err(error) if is_not_found(&error) => {
            // An earlier delete may have removed the journal but not everything stored beside it.
            let companions = Session::remove_leftover_companions(layout, wanted).map_err(failed)?;
            let input =
                crate::app::remove_saved_input(&layout.state_dir, wanted).map_err(failed)?;
            if companions || input {
                return Ok(json!({"session_id": wanted, "deleted": true}));
            }
            if missing_ok {
                return Ok(json!({"session_id": wanted, "deleted": false}));
            }
            return Err(error);
        }
        Err(error) => return Err(error),
    };
    delete_saved(layout, &info)?;
    Ok(json!({"session_id": wanted, "deleted": true}))
}

/// Removes one saved session with everything stored for it; shared with `dial sessions delete`.
/// A journal another writer holds is refused.
pub fn delete_saved(layout: &Layout, info: &crate::storage::session::SessionInfo) -> Result<()> {
    let wanted = info.id.as_str();
    if Session::open_elsewhere(&info.path) {
        return Err(coded(
            ErrorCode::Busy,
            "session is open in another process; close it there first",
        ));
    }
    // The journal and pin are handled together: once the journal is gone the pin is dropped even if
    // a companion file failed, and the error says the session was deleted. Saved unsent input goes
    // with the journal and stays with a journal that was kept.
    if let Err(error) = Session::open(&info.path)?.delete_with_pin(&layout.user_dir, wanted) {
        if error.journal_removed {
            // The companion failure is the one reported; a repeated delete retries both.
            let _ = crate::app::remove_saved_input(&layout.state_dir, wanted);
        }
        return Err(coded(ErrorCode::Failed, error));
    }
    crate::app::remove_saved_input(&layout.state_dir, wanted).map_err(|error| {
        coded(
            ErrorCode::Failed,
            format!(
                "session {wanted} was deleted but its saved unsent input could not be removed: {error:#}"
            ),
        )
    })?;
    Ok(())
}

/// Whether `error` is the protocol `not_found` refusal, as opposed to any other failure.
fn is_not_found(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<super::RequestError>()
        .is_some_and(|error| error.code == ErrorCode::NotFound)
}

/// Rename the exact project session without selecting it or running switch hooks.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::rpc) struct RenameParams {
    pub(in crate::rpc) session_id: String,
    title: String,
}

impl RenameParams {
    pub(in crate::rpc) fn parse(params: &Value) -> Result<Self> {
        let mut request: Self = decode_params(params)?;
        request.title = request
            .title
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if request.session_id.is_empty() || request.title.is_empty() {
            return Err(invalid(
                "rename_session requires an exact session id and a nonempty title",
            ));
        }
        Ok(request)
    }

    pub(in crate::rpc) fn rename_live(
        self,
        title: &crate::storage::session::LiveTitle,
    ) -> Result<Value> {
        let title = title
            .rename(&self.title)
            .map_err(|error| coded(ErrorCode::Failed, error))?;
        Ok(json!({"session_id": self.session_id, "title": title}))
    }

    pub(in crate::rpc) fn rename_saved(self, layout: &Layout) -> Result<Value> {
        let info = find(layout, &self.session_id)?;
        let busy = || {
            coded(
                ErrorCode::Busy,
                "session is open in another process; rename it there",
            )
        };
        let session = Session::open_exact_for_rename(layout, &info.path, &self.session_id)
            .map_err(|error| {
                if error
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|e| e.kind() == std::io::ErrorKind::WouldBlock)
                {
                    busy()
                } else {
                    coded(ErrorCode::Failed, error)
                }
            })?;
        let writer = session
            .live_title()
            .ok_or_else(|| coded(ErrorCode::Failed, "session writer is unavailable"))?;
        self.rename_live(&writer)
    }
}

/// Pins or unpins a session of this project. Idempotent.
pub(in crate::rpc) fn pin(layout: &Layout, params: &Value) -> Result<Value> {
    let wanted = params["session_id"]
        .as_str()
        .ok_or_else(|| invalid("pin_session requires params.session_id"))?;
    let pinned = params["pinned"]
        .as_bool()
        .ok_or_else(|| invalid("pin_session requires boolean params.pinned"))?;
    find(layout, wanted)?;
    let changed = session_pins::set(&layout.user_dir, wanted, pinned)?;
    Ok(json!({"session_id": wanted, "pinned": pinned, "changed": changed}))
}

#[cfg(test)]
mod tests;
