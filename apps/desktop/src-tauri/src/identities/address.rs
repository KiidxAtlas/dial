//! Resolve a leading, user-authored address without modifying the session selection.
use super::Store;
use crate::engine::IdentityContext;
use dial_client::Message;
use serde_json::json;
use tauri::{AppHandle, Manager};

/// Answer the engine's admission-time lookup, not a model-visible tool or selection change.
pub(crate) fn address_voice(
    app: &AppHandle,
    tab: &crate::tabs::Tab,
    update: &crate::engine::Update,
) {
    let crate::engine::Update::Message(Message::Event(event)) = update else {
        return;
    };
    if event.kind != "live_identity_address" || !tab.model.live_identity_address_supported {
        return;
    }
    let (Some(engine), Some(call_id)) = (tab.engine.as_ref(), event.body["call_id"].as_str())
    else {
        return;
    };
    let identity = tab
        .session()
        .filter(|session| event.session_id() == Some(*session))
        .and_then(|_| event.body["address"].as_str())
        .and_then(|address| app.state::<Store>().addressed_identity(address, false));
    let _ = engine.rpc(
        "host_tool_result",
        json!({"call_id":call_id,"output":json!({"identity_context":identity}).to_string()}),
    );
}

impl Store {
    pub(crate) fn addressed_identity(
        &self,
        address: &str,
        explicit_braces: bool,
    ) -> Option<IdentityContext> {
        let names = self.list().ok()?;
        let id = resolve(
            address,
            explicit_braces,
            names.iter().map(|row| {
                (
                    row.id.as_str(),
                    row.address_name.as_deref().unwrap_or(&row.name),
                )
            }),
        )?;
        self.build_rpc_context(id)
    }
}

fn normalize(name: &str) -> String {
    name.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn boundary(rest: &str) -> bool {
    let Some(first) = rest.chars().next() else {
        return true;
    };
    first.is_whitespace()
        || matches!(first, ',' | ':')
        || (matches!(first, '.' | '!' | '?' | ';')
            && rest[first.len_utf8()..]
                .chars()
                .next()
                .is_none_or(char::is_whitespace))
}

fn resolve<'a>(
    address: &str,
    explicit_braces: bool,
    names: impl Iterator<Item = (&'a str, &'a str)>,
) -> Option<&'a str> {
    let (address, exact) = if explicit_braces && let Some(braced) = address.strip_prefix('{') {
        let (name, rest) = braced.split_once('}')?;
        if !boundary(rest) {
            return None;
        }
        (name, true)
    } else {
        (address, false)
    };
    // Bound the prefix work independently of prompt size and the stored name limit.
    let prefixes: Vec<_> = address
        .char_indices()
        .map(|(i, _)| i)
        .chain(std::iter::once(address.len()))
        .take_while(|&i| i <= 512)
        .filter(|&i| i > 0 && boundary(&address[i..]) && (!exact || i == address.len()))
        .map(|i| (i, normalize(&address[..i])))
        .collect();
    let mut best = (0, None);
    for (id, name) in names {
        let name = normalize(name);
        if name.is_empty() {
            continue;
        }
        if let Some((len, _)) = prefixes.iter().rfind(|(_, prefix)| prefix == &name) {
            if *len > best.0 {
                best = (*len, Some(id));
            } else if *len == best.0 {
                best.1 = None;
            }
        }
    }
    best.1
}

#[cfg(test)]
mod tests;
