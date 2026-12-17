//! Agent-to-agent mailboxes for one parent agent's team.
//!
//! A parent opens a [`Team`]; its live workers enlist under their job id. A send only pushes onto
//! the recipient's bounded queue and signals a wake; it never waits for the recipient. Actionable
//! letters reach the model at its next step. Routine worker-to-parent progress uses a separate
//! mailbox so it can reach the UI without requesting a model step. A letter carries no authority.
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

/// Reserved recipient naming the team's parent agent.
pub const PARENT: &str = "parent";
/// Reserved recipient naming every other live worker in the team.
pub const ALL: &str = "all";
/// Largest message body accepted.
pub const MAX_TEXT_BYTES: usize = 32 * 1024;
/// Undelivered text one mailbox may hold, on top of its message-count limit.
const MAX_QUEUED_BYTES: usize = 256 * 1024;
/// Recent letters kept per participant, sent or received, for the Workers panel.
const TRAFFIC_KEEP: usize = 6;
/// Characters of a message shown in its traffic preview.
const PREVIEW_CHARS: usize = 80;
/// Finished workers remembered so a late send gets a receipt instead of an error.
const TOMBSTONES_KEEP: usize = 64;

/// One delivered message: who sent it, shown to the recipient, and its text.
#[derive(Clone)]
pub struct Letter {
    pub from: String,
    pub text: String,
}

/// One delivered letter as the Workers panel shows it: sender, recipient, and a short preview.
#[derive(Clone, Debug, PartialEq)]
pub struct Traffic {
    pub from: String,
    pub to: String,
    pub preview: String,
}

pub type Wake = Box<dyn Fn() + Send + Sync>;

#[derive(Default)]
struct Queue {
    letters: VecDeque<Letter>,
    bytes: usize,
    /// Prefix already published to the UI; only the progress inbox uses this cursor.
    shown: usize,
}

struct Inbox {
    queue: Mutex<Queue>,
    wake: Option<Wake>,
}

impl Inbox {
    fn new(wake: Option<Wake>) -> Arc<Self> {
        Arc::new(Self {
            queue: Mutex::default(),
            wake,
        })
    }

    /// Queues `letter` unless the count or byte budget is spent. The wake hook runs after the
    /// queue lock is released.
    fn push(&self, letter: Letter, limit: usize) -> Result<(), String> {
        {
            let mut queue = self.queue.lock().unwrap_or_else(|e| e.into_inner());
            if queue.letters.len() >= limit {
                return Err(format!("mailbox is full ({limit} undelivered messages)"));
            }
            if queue.bytes + letter.text.len() > MAX_QUEUED_BYTES {
                return Err("mailbox byte budget is full".into());
            }
            queue.bytes += letter.text.len();
            queue.letters.push_back(letter);
        }
        if let Some(wake) = &self.wake {
            wake();
        }
        crate::platform::wake::signal();
        Ok(())
    }

    fn drain(&self) -> Vec<Letter> {
        let mut queue = self.queue.lock().unwrap_or_else(|e| e.into_inner());
        queue.bytes = 0;
        queue.shown = 0;
        Vec::from(std::mem::take(&mut queue.letters))
    }
}

struct Member {
    label: String,
    inbox: Arc<Inbox>,
}

/// A retired worker: its label and final status (`completed`, `failed`, ...).
struct Tombstone {
    id: String,
    label: String,
    status: String,
}

struct Room {
    limit: usize,
    parent: Arc<Inbox>,
    /// UI-only progress cannot use up the actionable inbox's count or byte budget.
    parent_progress: Arc<Inbox>,
    workers: BTreeMap<String, Member>,
    traffic: BTreeMap<String, VecDeque<Traffic>>,
    /// Oldest first, at most [`TOMBSTONES_KEEP`].
    retired: VecDeque<Tombstone>,
    /// Shared findings, claims, check results and counters; see [`board`].
    board: board::Board,
}

/// Every open team, keyed by team id. A team lives while some [`Team`] handle does.
static ROOMS: Mutex<BTreeMap<u64, Room>> = Mutex::new(BTreeMap::new());
static NEXT_ROOM: AtomicU64 = AtomicU64::new(1);

fn rooms() -> std::sync::MutexGuard<'static, BTreeMap<u64, Room>> {
    ROOMS.lock().unwrap_or_else(|e| e.into_inner())
}

/// Handle to one parent's team. Clones share the team; the last drop closes every mailbox.
#[derive(Clone)]
pub struct Team(Arc<Seat>);

struct Seat(u64);

impl Drop for Seat {
    fn drop(&mut self) {
        rooms().remove(&self.0);
    }
}

/// A recipient that did not accept a letter, and why.
#[derive(Debug, PartialEq)]
pub struct Refusal {
    pub to: String,
    pub reason: String,
}

/// Per-recipient outcome of a send. An accepted letter is `queued`: it is delivered at the next
/// model step (and shown at the next controller pump for progress). The sender cannot know this
/// synchronously, so `delivered` is never claimed. A recipient that could not take the letter
/// (full mailbox) is listed with its reason. A recently finished worker is reported `finished`
/// with its final status and nothing is delivered; unknown recipients fail the whole send.
#[derive(Debug)]
pub struct Receipt {
    pub queued: Vec<String>,
    pub refused: Vec<Refusal>,
    /// (worker id, final status) of a finished recipient the letter was not delivered to.
    pub finished: Vec<(String, String)>,
}

impl Receipt {
    /// One `{to, status}` row per recipient, `status` being `queued`, `refused` (with `reason`) or
    /// `finished` (with the worker's final status and a note).
    pub fn json(&self) -> Value {
        let rows: Vec<Value> = self
            .queued
            .iter()
            .map(|to| json!({"to": to, "status": "queued"}))
            .chain(
                self.refused
                    .iter()
                    .map(|r| json!({"to": r.to, "status": "refused", "reason": r.reason})),
            )
            .chain(self.finished.iter().map(|(to, status)| {
                json!({"to": to, "status": "finished", "worker_status": status,
                    "note": "not delivered: this worker has already finished; read its result with `agent` action=status or action=wait instead of messaging it"})
            }))
            .collect();
        json!({"receipts": rows})
    }
}

impl Team {
    /// Opens a team whose mailboxes each hold at most `limit` letters.
    pub fn open(limit: usize) -> Self {
        let id = NEXT_ROOM.fetch_add(1, Ordering::Relaxed);
        rooms().insert(
            id,
            Room {
                limit,
                parent: Inbox::new(None),
                parent_progress: Inbox::new(None),
                workers: BTreeMap::new(),
                traffic: BTreeMap::new(),
                retired: VecDeque::new(),
                board: board::Board::default(),
            },
        );
        Self(Arc::new(Seat(id)))
    }

    fn id(&self) -> u64 {
        self.0.0
    }

    /// Sets the per-mailbox message-count limit (`task.inbox_limit`) for later sends.
    pub fn set_limit(&self, limit: usize) {
        if let Some(room) = rooms().get_mut(&self.id()) {
            room.limit = limit;
        }
    }

    /// Adds a worker mailbox. `wake` runs after each letter is queued for it.
    pub fn enlist(&self, id: &str, label: &str, wake: Wake) -> Result<(), String> {
        let mut rooms = rooms();
        let room = rooms.get_mut(&self.id()).ok_or("message team is closed")?;
        if room.workers.contains_key(id) {
            return Err(format!("{id} is already enlisted"));
        }
        room.workers.insert(
            id.to_owned(),
            Member {
                label: label.to_owned(),
                inbox: Inbox::new(Some(wake)),
            },
        );
        Ok(())
    }

    /// Recipients `who` can address: `parent` (for a worker) and every other live worker, as
    /// `{to, label}` rows. The parent is not listed for itself.
    pub fn roster(&self, who: &str) -> Value {
        let rooms = rooms();
        let Some(room) = rooms.get(&self.id()) else {
            return json!([]);
        };
        let mut rows = Vec::new();
        if who != PARENT {
            rows.push(json!({"to": PARENT}));
        }
        for (id, member) in &room.workers {
            if id != who {
                rows.push(json!({"to": id, "label": member.label}));
            }
        }
        json!(rows)
    }

    /// Removes a finished worker. Letters still queued for it are dropped; a later send to it gets
    /// a `finished` receipt naming `status` while its tombstone is kept.
    pub fn retire(&self, id: &str, status: &str) {
        if let Some(room) = rooms().get_mut(&self.id()) {
            let label = room
                .workers
                .remove(id)
                .map(|member| member.label)
                .unwrap_or_default();
            room.retired.retain(|tomb| tomb.id != id);
            if room.retired.len() == TOMBSTONES_KEEP {
                room.retired.pop_front();
            }
            room.retired.push_back(Tombstone {
                id: id.to_owned(),
                label,
                status: status.to_owned(),
            });
            room.board.retire(id);
        }
    }

    /// Runs `f` on this team's board; `None` once the team closed.
    pub(in crate::agent) fn with_board<T>(
        &self,
        f: impl FnOnce(&mut board::Board) -> T,
    ) -> Option<T> {
        rooms().get_mut(&self.id()).map(|room| f(&mut room.board))
    }

    /// Records a typed post from `from` (`parent` or a worker id).
    pub fn post(&self, from: &str, kind: &str, text: &str) -> Option<u64> {
        self.with_board(|board| board.post(from, kind, text))
    }

    /// Sets the workspace root the board uses to stamp and recheck cited file revisions.
    pub fn set_root(&self, root: &std::path::Path) {
        self.with_board(|board| board.set_root(root));
    }

    /// Records `owner`'s advisory scope claim and returns the overlapping claims by owner.
    pub fn claim(&self, owner: &str, scopes: &[String]) -> Vec<(String, Vec<String>)> {
        self.with_board(|board| board.claim(owner, scopes))
            .unwrap_or_default()
    }

    /// Every path live workers of this team claim, for the project peer registry.
    pub fn claimed_scopes(&self) -> Vec<String> {
        self.with_board(|board| board.claimed_scopes())
            .unwrap_or_default()
    }

    /// Stores the parent's latest view of project peers, so workers can see and relay to them.
    pub fn set_peers(&self, peers: Vec<Value>) {
        self.with_board(|board| board.set_peers(peers));
    }

    /// Collaboration counters of `who` as JSON.
    pub fn counters(&self, who: &str) -> Value {
        json!(
            self.with_board(|board| board.counters(who))
                .unwrap_or_default()
        )
    }

    /// Board summary for a worker that is starting; `None` when the board is empty.
    pub fn digest(&self, who: &str) -> Option<String> {
        self.with_board(|board| board.digest(who)).flatten()
    }

    /// The whole board, for `agent` status and the `task_board` RPC method.
    pub fn board_view(&self) -> Value {
        self.with_board(|board| board.view())
            .unwrap_or_else(|| json!({}))
    }

    /// The mailbox of `who` (`parent` or a worker id). The rooms lock is released on return, so
    /// callers lock only the inbox.
    fn inbox(&self, who: &str) -> Option<Arc<Inbox>> {
        let rooms = rooms();
        let room = rooms.get(&self.id())?;
        if who == PARENT {
            Some(room.parent.clone())
        } else {
            room.workers.get(who).map(|member| member.inbox.clone())
        }
    }

    /// Takes every queued letter for `who` (`parent` or a worker id), in send order.
    pub fn drain(&self, who: &str) -> Vec<Letter> {
        self.inbox(who)
            .map(|inbox| inbox.drain())
            .unwrap_or_default()
    }

    fn progress_inbox(&self) -> Option<Arc<Inbox>> {
        rooms()
            .get(&self.id())
            .map(|room| room.parent_progress.clone())
    }

    /// Reads only progress not previously shown in the UI, without removing it from the inbox.
    pub fn progress_for_ui(&self) -> Vec<Letter> {
        let Some(inbox) = self.progress_inbox() else {
            return Vec::new();
        };
        let mut queue = inbox.queue.lock().unwrap_or_else(|e| e.into_inner());
        let fresh = queue.letters.range(queue.shown..).cloned().collect();
        queue.shown = queue.letters.len();
        fresh
    }

    /// Takes displayed progress for an already-admitted model request. An update that raced the
    /// previous UI pump remains queued, so taking progress for the model never hides it from the UI.
    pub fn drain_progress(&self) -> Vec<Letter> {
        let Some(inbox) = self.progress_inbox() else {
            return Vec::new();
        };
        let mut queue = inbox.queue.lock().unwrap_or_else(|e| e.into_inner());
        let shown = std::mem::take(&mut queue.shown);
        let letters: Vec<_> = queue.letters.drain(..shown).collect();
        queue.bytes -= letters
            .iter()
            .map(|letter| letter.text.len())
            .sum::<usize>();
        letters
    }

    /// Whether `who` has undelivered actionable letters. Never takes them.
    pub fn has_mail(&self, who: &str) -> bool {
        self.inbox(who).is_some_and(|inbox| {
            let queue = inbox.queue.lock().unwrap_or_else(|e| e.into_inner());
            !queue.letters.is_empty()
        })
    }

    /// Sends `text` from `from` (`parent` or a worker id) to `to`. Never blocks on the recipient.
    /// A single recipient that refuses the letter makes the whole send fail; a broadcast reports
    /// each refusal in the receipt.
    pub fn send(&self, from: &str, to: &str, text: &str) -> Result<Receipt, String> {
        self.send_with(from, to, text, false)
    }

    /// Queues a routine worker update for the parent UI without waking the parent model.
    pub fn send_progress(&self, from: &str, to: &str, text: &str) -> Result<Receipt, String> {
        if from == PARENT || to != PARENT {
            return Err("progress messages must be sent by a live worker to parent".into());
        }
        self.send_with(from, to, text, true)
    }

    fn send_with(
        &self,
        from: &str,
        to: &str,
        text: &str,
        progress: bool,
    ) -> Result<Receipt, String> {
        if text.trim().is_empty() {
            return Err("message text is empty".into());
        }
        if text.len() > MAX_TEXT_BYTES {
            return Err(format!("message must be at most {MAX_TEXT_BYTES} bytes"));
        }
        let (limit, sender, targets) = {
            let rooms = rooms();
            let room = rooms.get(&self.id()).ok_or("message team is closed")?;
            let sender = if from == PARENT {
                PARENT.to_owned()
            } else {
                let member = room
                    .workers
                    .get(from)
                    .ok_or("sender is no longer a live worker")?;
                display(from, &member.label)
            };
            if progress {
                let target = (PARENT.to_owned(), room.parent_progress.clone());
                (room.limit, sender, vec![target])
            } else {
                match resolve(room, from, to)? {
                    Resolved::Live(targets) => (room.limit, sender, targets),
                    Resolved::Finished(id, status) => {
                        return Ok(Receipt {
                            queued: Vec::new(),
                            refused: Vec::new(),
                            finished: vec![(id, status)],
                        });
                    }
                }
            }
        };
        let broadcast = to == ALL;
        let mut receipt = Receipt {
            queued: Vec::new(),
            refused: Vec::new(),
            finished: Vec::new(),
        };
        for (id, inbox) in targets {
            let letter = Letter {
                from: sender.clone(),
                text: text.to_owned(),
            };
            match inbox.push(letter, limit) {
                Ok(()) => receipt.queued.push(id),
                Err(reason) if broadcast => receipt.refused.push(Refusal { to: id, reason }),
                Err(why) => return Err(why),
            }
        }
        if !receipt.queued.is_empty() {
            self.record(from, &receipt.queued, text);
        }
        Ok(receipt)
    }

    /// Appends one entry per recipient to the sender's and each recipient's traffic log.
    fn record(&self, from: &str, to: &[String], text: &str) {
        let preview = preview(text);
        let mut rooms = rooms();
        let Some(room) = rooms.get_mut(&self.id()) else {
            return;
        };
        for recipient in to {
            let entry = Traffic {
                from: from.to_owned(),
                to: recipient.clone(),
                preview: preview.clone(),
            };
            keep(
                room.traffic.entry(from.to_owned()).or_default(),
                entry.clone(),
            );
            keep(room.traffic.entry(recipient.clone()).or_default(), entry);
        }
    }

    /// Recent traffic involving `who` (`parent` or a worker id), oldest first.
    pub fn traffic(&self, who: &str) -> Vec<Traffic> {
        rooms()
            .get(&self.id())
            .and_then(|room| room.traffic.get(who))
            .map(|log| log.iter().cloned().collect())
            .unwrap_or_default()
    }
}

fn display(id: &str, label: &str) -> String {
    if label.is_empty() || label == id {
        id.to_owned()
    } else {
        format!("{id} ({label})")
    }
}

/// Appends `entry`, dropping the oldest one once the log holds [`TRAFFIC_KEEP`] entries.
fn keep(log: &mut VecDeque<Traffic>, entry: Traffic) {
    if log.len() == TRAFFIC_KEEP {
        log.pop_front();
    }
    log.push_back(entry);
}

/// First non-blank line of `text`, cut to [`PREVIEW_CHARS`] characters with an ellipsis.
fn preview(text: &str) -> String {
    let line = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default();
    let mut out: String = line.chars().take(PREVIEW_CHARS).collect();
    if line.chars().count() > PREVIEW_CHARS {
        out.push('…');
    }
    out
}

/// `message` only reaches workers of this session; the top-level session routes peer ids itself and
/// relays a worker's letter to a peer when the parent agent decides to.
const PEERS_HINT: &str = "Other Dial sessions in this checkout are addressed by their 32-hex peer id; a worker's letter to a peer id is queued for the parent to relay.";

/// Project peer instance ids are 32 lowercase hex digits; worker ids are `task-N`.
pub(in crate::agent) fn is_peer_id(to: &str) -> bool {
    to.len() == 32
        && to
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Where a send goes: live mailboxes, or a recently finished worker (id, final status).
enum Resolved {
    Live(Vec<(String, Arc<Inbox>)>),
    Finished(String, String),
}

/// Live recipients `from` can address, for an unknown-recipient error.
fn live_names(room: &Room, from: &str) -> String {
    let mut names: Vec<String> = Vec::new();
    if from != PARENT {
        names.push(PARENT.to_owned());
    }
    names.extend(
        room.workers
            .iter()
            .filter(|(id, _)| id.as_str() != from)
            .map(|(id, member)| display(id, &member.label)),
    );
    if names.is_empty() {
        "none".to_owned()
    } else {
        names.join(", ")
    }
}

/// Maps a recipient name to its mailboxes. `all` is a broadcast, `parent` is the parent mailbox,
/// and anything else is a worker id, or else a unique worker label, or else a finished worker.
fn resolve(room: &Room, from: &str, to: &str) -> Result<Resolved, String> {
    if to == ALL {
        let targets: Vec<_> = room
            .workers
            .iter()
            .filter(|(id, _)| id.as_str() != from)
            .map(|(id, member)| (id.clone(), member.inbox.clone()))
            .collect();
        if targets.is_empty() {
            return Err(format!(
                "no other live worker to receive a broadcast. {PEERS_HINT}"
            ));
        }
        return Ok(Resolved::Live(targets));
    }
    if to == PARENT {
        if from == PARENT {
            return Err("an agent cannot message itself".into());
        }
        return Ok(Resolved::Live(vec![(
            PARENT.to_owned(),
            room.parent.clone(),
        )]));
    }
    let id = match room.workers.get(to) {
        Some(_) => to.to_owned(),
        None => {
            let matches: Vec<&String> = room
                .workers
                .iter()
                .filter(|(_, member)| member.label == to)
                .map(|(id, _)| id)
                .collect();
            match matches.as_slice() {
                [id] => (*id).clone(),
                [] => {
                    // Newest tombstone first: an id, or a label no live worker holds.
                    if let Some(tomb) =
                        room.retired.iter().rev().find(|tomb| {
                            tomb.id == to || (!tomb.label.is_empty() && tomb.label == to)
                        })
                    {
                        return Ok(Resolved::Finished(tomb.id.clone(), tomb.status.clone()));
                    }
                    if is_peer_id(to) {
                        return Err(format!(
                            "{to} is not a live worker; it looks like a project peer id. {PEERS_HINT}"
                        ));
                    }
                    return Err(format!(
                        "no live recipient named {to}; live recipients: {}. Use parent, all, a live task id, or a live task label. {PEERS_HINT}",
                        live_names(room, from)
                    ));
                }
                _ => {
                    return Err(format!(
                        "label {to} matches several live workers; address one by task id"
                    ));
                }
            }
        }
    };
    if id == from {
        return Err("an agent cannot message itself".into());
    }
    let inbox = room.workers[&id].inbox.clone();
    Ok(Resolved::Live(vec![(id, inbox)]))
}

pub mod board;
#[cfg(test)]
mod tests;
