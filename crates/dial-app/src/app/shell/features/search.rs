//! `/search`: past-session full-text search off the interactive path.
//!
//! `Session::search` syncs and queries the SQLite index, which can take long on a large project.
//! It runs on one background worker, the same `mpsc` job shape `/commit` uses
//! (`commands/commit.rs`). At most one search runs at a time and at most one newer request waits
//! behind it; a newer request replaces the waiting one.
//!
//! Request identity is a context revision. The context is the project state directory plus the
//! session id. Each change bumps the revision: a change seen by `sync` at a request or poll, or an
//! explicit `invalidate` made where the shell changes its session. The explicit bump is what keeps
//! a switch away and back between two polls from reviving an older request. A result publishes
//! only when it answers the latest request and the revision has not moved since that request
//! started. A running worker cannot be interrupted, so a stale one finishes in the background and
//! its result is discarded.

use crate::app::display::short;
use crate::app::shell::Shell;
use crate::config::paths::Layout;
use crate::storage::session::{SearchHit, Session};
use anyhow::anyhow;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, TryRecvError};

/// Grow the ranked result window on demand; retain a bounded amount of preview text.
const SEARCH_LIMIT: usize = 50;
const SEARCH_MAX: usize = 1000;

/// Tests inject the index query; production calls the existing storage search owner.
type Runner = Arc<dyn Fn(&Layout, &str, usize) -> anyhow::Result<Vec<SearchHit>> + Send + Sync>;

#[derive(Debug)]
struct Page {
    hits: Arc<[SearchHit]>,
    titles: Arc<std::collections::HashMap<String, String>>,
    has_more: bool,
    limit: usize,
}

impl AsRef<[SearchHit]> for Page {
    fn as_ref(&self) -> &[SearchHit] {
        &self.hits
    }
}

/// A finished search that still belongs to the latest request in the current context.
pub(in crate::app) struct Outcome {
    pub(in crate::app) query: String,
    result: anyhow::Result<Page>,
}

struct Request {
    id: u64,
    revision: u64,
    layout: Layout,
    query: String,
    limit: usize,
}

struct Running {
    id: u64,
    revision: u64,
    query: String,
    events: Receiver<anyhow::Result<Page>>,
}

/// Latest-request search state: at most one running worker and one waiting request.
pub(in crate::app) struct Search {
    next_id: u64,
    latest: u64,
    /// Bumped on every project or session change; a request is valid only for the revision it saw.
    revision: u64,
    /// The `(state_dir, session id)` the revision last described.
    context: Option<(PathBuf, String)>,
    running: Option<Running>,
    queued: Option<Request>,
    runner: Runner,
    ready: Option<(String, Page)>,
    origin: Option<String>,
}

impl Default for Search {
    fn default() -> Self {
        Self::with_runner(Arc::new(Session::search))
    }
}

impl Search {
    fn with_runner(runner: Runner) -> Self {
        Self {
            next_id: 0,
            latest: 0,
            revision: 0,
            context: None,
            running: None,
            queued: None,
            runner,
            ready: None,
            origin: None,
        }
    }

    /// Whether a request is running or waiting. Keeps the event loop polling at its tick rate.
    pub(in crate::app) fn is_pending(&self) -> bool {
        self.running.is_some() || self.queued.is_some()
    }

    /// Marks the context changed now, so requests started before this point are stale even if the
    /// shell switches back before the next poll.
    pub(in crate::app) fn invalidate(&mut self) {
        self.revision += 1;
        self.ready = None;
    }

    /// Records the context a request or poll sees; a difference counts as a change.
    fn sync(&mut self, layout: &Layout, session: &str) {
        if !self
            .context
            .as_ref()
            .is_some_and(|(state, id)| state == &layout.state_dir && id == session)
        {
            if self
                .context
                .as_ref()
                .is_some_and(|(state, _)| state != &layout.state_dir)
            {
                self.origin = None;
            }
            self.context = Some((layout.state_dir.clone(), session.to_owned()));
            self.invalidate();
        }
    }

    /// Makes `query` the latest request in the current context and returns at once.
    pub(in crate::app) fn request(&mut self, layout: &Layout, session: &str, query: &str) {
        self.ready = None;
        self.request_window(layout, session, query, SEARCH_LIMIT);
    }

    fn request_window(&mut self, layout: &Layout, session: &str, query: &str, limit: usize) {
        self.sync(layout, session);
        self.next_id += 1;
        self.latest = self.next_id;
        // Replaces any waiting request: only the latest query is worth running.
        self.queued = Some(Request {
            id: self.latest,
            revision: self.revision,
            layout: layout.clone(),
            query: query.to_owned(),
            limit,
        });
        if self.running.is_none() {
            self.start_queued();
        }
    }

    /// Collects finished searches without blocking. Returns only results that still matter.
    pub(in crate::app) fn poll(&mut self, layout: &Layout, session: &str) -> Vec<Outcome> {
        self.sync(layout, session);
        let mut outcomes = Vec::new();
        loop {
            let Some(run) = self.running.take() else {
                if self.start_queued() {
                    continue;
                }
                break;
            };
            match run.events.try_recv() {
                Ok(result) => outcomes.extend(self.finish(run, result)),
                Err(TryRecvError::Empty) => {
                    self.running = Some(run);
                    break;
                }
                Err(TryRecvError::Disconnected) => {
                    let result = Err(anyhow!("the search worker stopped unexpectedly"));
                    outcomes.extend(self.finish(run, result));
                }
            }
        }
        outcomes
    }

    /// Starts the waiting request unless the context changed after it was made. A stale request
    /// is dropped rather than run against another session's or project's state.
    fn start_queued(&mut self) -> bool {
        let Some(request) = self.queued.take() else {
            return false;
        };
        if request.revision != self.revision {
            return false;
        }
        let (events_tx, events_rx) = mpsc::channel();
        let runner = Arc::clone(&self.runner);
        let layout = request.layout;
        let query = request.query.clone();
        std::thread::spawn(move || {
            let result = runner(&layout, &query, request.limit + 1).map(|mut hits| {
                let has_more = hits.len() > request.limit;
                hits.truncate(request.limit);
                let titles = Session::search_titles(&layout, &hits);
                Page {
                    hits: hits.into(),
                    titles: Arc::new(titles),
                    has_more,
                    limit: request.limit,
                }
            });
            let _ = events_tx.send(result);
        });
        self.running = Some(Running {
            id: request.id,
            revision: request.revision,
            query: request.query,
            events: events_rx,
        });
        true
    }

    /// Publishes a result only when it answers the latest request and the context has not changed
    /// since that request started.
    fn finish(&self, run: Running, result: anyhow::Result<Page>) -> Option<Outcome> {
        (run.id == self.latest && run.revision == self.revision).then_some(Outcome {
            query: run.query,
            result,
        })
    }

    /// Waits for every running and waiting request to finish. Tests only: the shell never blocks.
    #[cfg(test)]
    fn settle(&mut self, layout: &Layout, session: &str) -> Vec<Outcome> {
        self.sync(layout, session);
        let mut outcomes = Vec::new();
        loop {
            match self.running.take() {
                Some(run) => {
                    let result = run
                        .events
                        .recv()
                        .unwrap_or_else(|_| Err(anyhow!("the search worker stopped unexpectedly")));
                    outcomes.extend(self.finish(run, result));
                }
                None if !self.start_queued() => break,
                None => {}
            }
        }
        outcomes
    }

    /// First conversation in a search excursion; repeated opens do not replace it.
    pub(in crate::app) fn remember_origin(&mut self, session: &str) {
        self.origin.get_or_insert_with(|| session.to_owned());
    }

    pub(in crate::app) fn origin(&self) -> Option<&str> {
        self.origin.as_deref()
    }

    pub(in crate::app) fn clear_origin(&mut self) {
        self.origin = None;
    }
}

/// The `/search` transcript text for a finished search. Errors stay visible with their full chain.
pub(in crate::app::shell) fn search_text<T: AsRef<[SearchHit]>>(
    query: &str,
    result: &anyhow::Result<T>,
) -> String {
    match result {
        Ok(hits) if hits.as_ref().is_empty() => format!("No past messages match \"{query}\"."),
        Ok(hits) => hits
            .as_ref()
            .iter()
            .map(|hit| format!("{} [{}] {}", short(&hit.session_id), hit.role, hit.snippet))
            .collect::<Vec<_>>()
            .join("\n"),
        Err(error) => format!("error: {error:#}"),
    }
}

impl Shell {
    /// Records the session the shell now shows. A real change invalidates pending searches, even
    /// when the shell later switches back.
    pub(in crate::app) fn set_session_id(&mut self, id: &str) {
        if self.session_id != id {
            if !self.session_id.is_empty() && !self.recovery_session_changed(id) {
                return;
            }
            self.session_id = id.to_owned();
            self.policy_log = Default::default();
            self.search.invalidate();
        }
    }

    /// Starts a background search for `query` in the current project and session.
    pub(in crate::app::shell) fn start_search(&mut self, layout: &Layout, query: &str) {
        self.search.request(layout, &self.session_id, query);
        self.note("Search", "Searching past messages…");
    }

    pub(in crate::app::shell) fn note_search_unavailable(&mut self) {
        self.note(
            "Search",
            if self.search.is_pending() {
                "Search in progress. Use /search when ready."
            } else {
                Self::SEARCH_USAGE
            },
        );
    }

    /// Increase the existing query's ranked window through the same worker and context checks.
    pub(in crate::app::shell) fn more_search(&mut self, layout: &Layout) {
        self.search.sync(layout, &self.session_id);
        if self.search.is_pending() {
            self.note(
                "Search",
                "Search in progress. Wait for the current results.",
            );
            return;
        }
        let Some((query, page)) = &self.search.ready else {
            self.note("Search", "No current search. Use /search <query> first.");
            return;
        };
        if !page.has_more {
            self.note("Search", "All current matches are already loaded.");
        } else if page.limit >= SEARCH_MAX {
            self.note(
                "Search",
                "Result window limit reached. Refine with /search <query>.",
            );
        } else {
            let query = query.clone();
            let limit = (page.limit + SEARCH_LIMIT).min(SEARCH_MAX);
            self.search
                .request_window(layout, &self.session_id, &query, limit);
            self.note(
                "Search",
                "Loading more matches… Use /search results when ready.",
            );
        }
    }

    /// Reopen the last published page without repeating the index query or copying hit bodies.
    pub(in crate::app::shell) fn search_panel(
        &mut self,
        layout: &Layout,
    ) -> Option<crate::ui::overlay::history_search::HistorySearchOverlay> {
        self.search.sync(layout, &self.session_id);
        let (query, page) = self.search.ready.as_ref()?;
        Some(
            crate::ui::overlay::history_search::HistorySearchOverlay::from_shared(
                query.clone(),
                Arc::clone(&page.hits),
                Arc::clone(&page.titles),
                self.search.origin.is_some(),
            )
            .with_more(page.has_more, page.limit < SEARCH_MAX),
        )
    }

    /// Notes finished searches. Returns whether anything was published.
    pub(in crate::app::shell) fn poll_search(&mut self, layout: &Layout) -> bool {
        let outcomes = self.search.poll(layout, &self.session_id);
        let handled = !outcomes.is_empty();
        for outcome in outcomes {
            // An expanded page overlaps the first one; don't replay its snippets into chat.
            if self.search.ready.is_none()
                || !outcome.result.as_ref().is_ok_and(|p| !p.hits.is_empty())
            {
                self.note("Search", search_text(&outcome.query, &outcome.result));
            }
            if let Ok(page) = outcome.result {
                if page.hits.is_empty() {
                    self.search.ready = Some((outcome.query, page));
                    continue;
                }
                let count = page.hits.len();
                self.note(
                    "Search",
                    format!(
                        "{count} loaded{}",
                        if page.has_more {
                            if page.limit < SEARCH_MAX {
                                "; more matches exist. Use /search more."
                            } else {
                                "; result window limit reached. Refine with /search <query>."
                            }
                        } else {
                            "; all current matches."
                        }
                    ),
                );
                self.search.ready = Some((outcome.query, page));
                self.note(
                    "Search",
                    "Use /search to inspect matches and open a conversation.",
                );
            }
        }
        handled
    }
}

#[cfg(test)]
mod tests;
