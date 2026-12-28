//! `dial://` links from web pages, documents and other apps.
//!
//! Any page can open one, so a link is only a request: this module checks it and queues it, and the
//! window asks the user before acting (`links.ts`). A link never sends a message.
//!
//! - `dial://open?path=/absolute/folder` opens a project folder.
//! - `dial://prompt?text=…` adds text to the message box.
//! - `dial://` alone brings the window forward.

use serde::Serialize;
use std::path::Path;
use std::sync::{Mutex, PoisonError};
use tauri::{State, Url};

#[cfg(test)]
mod tests;

/// Tells the window that [`take_links`] has something new.
#[cfg(target_os = "macos")]
pub const EVENT: &str = "dial-link";
/// A page that opens links in a loop must not queue endless questions.
const MAX_PENDING: usize = 5;
const MAX_TEXT: usize = 8_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Link {
    Show,
    Open { path: String },
    Prompt { text: String },
    Invalid { reason: String },
}

/// Whether `text` is a link for Dial, valid or not.
pub fn is_link(text: &str) -> bool {
    text.get(..5)
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("dial:"))
}

pub fn parse(text: &str) -> Link {
    read(text).unwrap_or_else(|reason| Link::Invalid {
        reason: reason.into(),
    })
}

fn read(text: &str) -> Result<Link, &'static str> {
    let url = Url::parse(text).map_err(|_| "it is not a valid address")?;
    if url.scheme() != "dial" {
        return Err("it is not a Dial link");
    }
    let value = |name: &str| {
        url.query_pairs()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.into_owned())
            .filter(|value| !value.trim().is_empty())
    };
    if !matches!(url.path(), "" | "/") {
        return Err("this version of Dial does not know that action");
    }
    match url.host_str().unwrap_or("").to_ascii_lowercase().as_str() {
        "" => Ok(Link::Show),
        "open" => {
            let path = value("path").ok_or("it does not name a folder")?;
            if path.chars().any(|c| c.is_control() || hidden(c)) {
                return Err("the folder name contains hidden characters");
            }
            // Even looking at a network folder on Windows can send the user's sign-in to its server.
            if path.starts_with("\\\\") || path.starts_with("//") {
                return Err("it points to a network folder");
            }
            if !Path::new(&path).is_absolute() {
                return Err("it needs the folder's full path");
            }
            Ok(Link::Open { path })
        }
        "prompt" => {
            let text = value("text").ok_or("it has no text")?.replace("\r\n", "\n");
            if text.chars().count() > MAX_TEXT {
                return Err("its text is too long");
            }
            // The user approves what they can see, so refuse text that hides part of itself.
            if text
                .chars()
                .any(|c| (c.is_control() && !matches!(c, '\n' | '\t')) || hidden(c))
            {
                return Err("its text contains hidden characters");
            }
            Ok(Link::Prompt { text })
        }
        _ => Err("this version of Dial does not know that action"),
    }
}

/// Invisible or direction-changing characters that make shown text differ from the real text.
fn hidden(c: char) -> bool {
    matches!(c, '\u{200B}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}'
        | '\u{2060}'..='\u{2069}' | '\u{FEFF}' | '\u{E0000}'..='\u{E007F}')
}

/// Links waiting for the window, which may not have loaded yet.
#[derive(Default)]
pub struct Links(Mutex<Vec<Link>>);

impl Links {
    pub fn new(first: Option<Link>) -> Self {
        Self(Mutex::new(first.into_iter().collect()))
    }

    pub fn push(&self, link: Link) {
        let mut pending = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if pending.len() < MAX_PENDING && !pending.contains(&link) {
            pending.push(link);
        }
    }

    fn take(&self) -> Vec<Link> {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

#[tauri::command]
pub fn take_links(links: State<'_, Links>) -> Vec<Link> {
    links.take()
}
