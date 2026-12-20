//! Session-scoped rendered snapshots. Never a source of authorization.
use super::super::pipeline::Rendered;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const MAX_BYTES: usize = 8 * 1024 * 1024;
const MAX_PAGES: usize = 16;

struct Entry {
    key: String,
    page: Arc<Rendered>,
    expires: Instant,
    bytes: usize,
}

impl std::fmt::Debug for Pages {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pages").finish_non_exhaustive()
    }
}

#[derive(Default)]
pub(in crate::tools) struct Pages(Mutex<VecDeque<Entry>>);

impl Pages {
    pub(super) fn lookup(&self, key: &str, fresh: bool) -> Option<Arc<Rendered>> {
        let mut pages = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let now = Instant::now();
        pages.retain(|p| p.expires > now && !(fresh && p.key == key));
        let index = pages.iter().position(|p| p.key == key)?;
        let hit = pages.remove(index)?;
        let page = hit.page.clone();
        pages.push_back(hit);
        Some(page)
    }

    pub(super) fn insert(&self, key: String, page: Arc<Rendered>, ttl: Duration) {
        let bytes =
            key.capacity() + page.url.capacity() + page.media.capacity() + page.text.capacity();
        if bytes > MAX_BYTES || ttl.is_zero() || page.truncated || page.status == 206 {
            return;
        }
        let mut pages = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        pages.retain(|p| p.key != key);
        let mut used = pages.iter().map(|p| p.bytes).sum::<usize>();
        while pages.len() >= MAX_PAGES || used + bytes > MAX_BYTES {
            let Some(old) = pages.pop_front() else { break };
            used -= old.bytes;
        }
        pages.push_back(Entry {
            key,
            page,
            expires: Instant::now() + ttl,
            bytes,
        });
    }
}

/// Stop *before* an incomplete line so the cursor never skips unread text. Only
/// an oversized first row needs a preview instead of a line continuation.
pub(super) fn rows(
    text: &str,
    spans: Vec<super::select::Span>,
    room: usize,
    mut remaining: usize,
) -> (String, Option<usize>, bool) {
    let mut shown = String::new();
    let mut last = None;
    let mut lines = text.lines().enumerate().peekable();
    for span in spans {
        while let Some(&(index, line)) = lines.peek() {
            let n = index + 1;
            if n > span.end {
                break;
            }
            lines.next();
            if n < span.start {
                continue;
            }
            let gap = usize::from(last.is_some());
            let bytes = room.saturating_sub(shown.len() + gap);
            let part = &line[..line.floor_char_boundary(bytes.min(line.len()))];
            let chars = remaining.saturating_sub(gap);
            let end = part
                .char_indices()
                .nth(chars.min(part.len()))
                .map_or(part.len(), |(i, _)| i);
            if end < line.len() || remaining < gap || shown.len() + gap > room {
                if last.is_none() {
                    shown.push_str(&part[..end]);
                }
                return (shown, last, last.is_none());
            }
            if gap > 0 {
                shown.push('\n');
            }
            shown.push_str(line);
            remaining -= line.chars().count() + gap;
            last = Some(n);
        }
    }
    (shown, last, false)
}
