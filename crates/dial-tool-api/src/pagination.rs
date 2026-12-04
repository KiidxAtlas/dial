//! Standardized cursor/offset pagination for `read`, `find`, `glob`, and `search` tools.

use serde::{Deserialize, Serialize};

/// Canonical pagination parameters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PageRequest {
    #[serde(default)]
    pub offset: usize,
    pub limit: usize,
}

impl PageRequest {
    pub fn new(offset: usize, limit: usize) -> Self {
        Self { offset, limit }
    }
}

/// Canonical paginated slice with honest `total`, `truncated`, and `next_offset` metadata so
/// callers never lose track of remaining entries or receive negative/stale cursors.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PagedResult<T> {
    pub items: Vec<T>,
    pub offset: usize,
    pub total: usize,
    pub truncated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_offset: Option<usize>,
}

impl<T> PagedResult<T> {
    /// Slices `all` cleanly according to `req`, clamping out-of-range offsets without panicking.
    pub fn paginate(all: Vec<T>, req: PageRequest) -> Self {
        let total = all.len();
        let start = req.offset.min(total);
        let limit = req.limit;
        let items: Vec<T> = all.into_iter().skip(start).take(limit).collect();
        let end = start + items.len();
        let truncated = end < total;
        let next_offset = truncated.then_some(end);
        Self {
            items,
            offset: start,
            total,
            truncated,
            next_offset,
        }
    }
}
