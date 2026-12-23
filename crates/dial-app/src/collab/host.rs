//! Host side of a collab room. Owns the relay socket, admits guests, and replicates the session log.
//!
//! Protocol: guests prove write authority against a fresh host challenge, without sending a token.
//! The host replies with a signed `welcome` (carrying `readOnly`), streams the full log as
//! `snapshot-chunk` frames to that peer, and then
//! broadcasts each new log entry as a sequence-numbered `entry` frame. Guest `prompt`/`abort`
//! frames are queued for the host agent, and only from writable guests while `allow_guest_steering`
//! is on. That queue is bounded: excess prompts get an explicit `error` reply, and aborts coalesce.
//! With `allow_guest_answers`, an open host question is sent to writable guests as a `question`
//! frame; the first authorized `answer` (its proof binds `"<id>:<choice>"`) settles it, and
//! `question-closed` withdraws it. Tool approvals are never offered to guests.
use super::crypto::{
    RoomKey, WRITE_TOKEN_BYTES, generate_room_key, generate_write_token, random_bytes,
    request_proof, secrets_equal, write_proof,
};
use super::protocol::{
    COLLAB_PROTO, Control, bounded_json, clip_middle, format_link, frame, generate_room_id,
    normalize_relay_origin, snapshot_chunks,
};
use super::registry::{self, HostRecord};
use super::socket::{Role, SnapshotCharge, Socket, SocketEvent, SocketOptions};
use crate::storage::session::{COMPANION_NOTICE_KEY, MessageCursor, Session};
use anyhow::{Result, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

const NAME_MAX_CHARS: usize = 64;
/// Guest prompts that may wait for the host agent at once.
const MAX_QUEUED_PROMPTS: usize = 8;
/// Prompt text bytes that may wait for the host agent at once.
const MAX_QUEUED_PROMPT_BYTES: usize = 256 * 1024;
/// Largest single guest prompt.
const MAX_PROMPT_BYTES: usize = 64 * 1024;
/// Question text shown to guests; longer titles and bodies keep their head and tail.
const QUESTION_TITLE_BYTES: usize = 256;
const QUESTION_BODY_BYTES: usize = 16 * 1024;

/// A host question currently offered to writable guests.
struct OpenQuestion {
    id: u64,
    frame: Value,
    options: usize,
    /// The first authorized answer: option index and the answering guest's name.
    answer: Option<(usize, String)>,
}

/// Why a guest request was not queued. The host replies to the guest with [`Refusal::message`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    PromptTooLarge,
    Busy,
}

impl Refusal {
    fn message(&self) -> String {
        match self {
            Refusal::PromptTooLarge => {
                format!("prompt exceeds the {MAX_PROMPT_BYTES}-byte guest limit")
            }
            Refusal::Busy => "the host agent already has guest prompts queued; retry after the running turn finishes".into(),
        }
    }
}

/// Admit one guest request into the host's steering queue. Aborts coalesce into one pending abort
/// and never count against the prompt budget. Prompts are bounded by count, bytes and size.
fn queue_steer(queue: &mut Vec<Steer>, action: Steer) -> Result<(), Refusal> {
    match action {
        Steer::Abort => {
            if !queue.contains(&Steer::Abort) {
                queue.push(Steer::Abort);
            }
            Ok(())
        }
        Steer::Prompt(text) => {
            if text.len() > MAX_PROMPT_BYTES {
                return Err(Refusal::PromptTooLarge);
            }
            let (count, bytes) = queue
                .iter()
                .fold((0usize, 0usize), |(count, bytes), steer| match steer {
                    Steer::Prompt(queued) => (count + 1, bytes + queued.len()),
                    Steer::Abort => (count, bytes),
                });
            if count >= MAX_QUEUED_PROMPTS || bytes + text.len() > MAX_QUEUED_PROMPT_BYTES {
                return Err(Refusal::Busy);
            }
            queue.push(Steer::Prompt(text));
            Ok(())
        }
    }
}

/// Host-agent work requested by a guest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Steer {
    Prompt(String),
    Abort,
}

struct GuestPeer {
    name: String,
    writable: bool,
    challenge: String,
    request_sequence: u64,
}

impl GuestPeer {
    fn authorize(&mut self, token: Option<&[u8; WRITE_TOKEN_BYTES]>, msg: &Value) -> bool {
        let (Some(token), Some(sequence), Some(proof), Some(kind)) = (
            token,
            msg["requestSeq"].as_u64(),
            msg["authorization"].as_str(),
            msg["t"].as_str(),
        ) else {
            return false;
        };
        if !self.writable || sequence <= self.request_sequence {
            return false;
        }
        let expected = request_proof(
            token,
            &self.challenge,
            sequence,
            kind,
            msg["text"].as_str().unwrap_or(""),
        );
        if !secrets_equal(expected.as_bytes(), proof.as_bytes()) {
            return false;
        }
        self.request_sequence = sequence;
        true
    }
}

fn shared_messages<'a>(
    messages: impl Iterator<Item = &'a Value> + Clone,
) -> impl Iterator<Item = &'a Value> + Clone {
    messages.filter(|message| message["role"] != "user" || message[COMPANION_NOTICE_KEY] != true)
}

/// Update the replicated projection independently of transport. Reconcile the startup snapshot
/// once; subsequent syncs serialize only newly archived messages.
#[expect(
    clippy::rc_buffer,
    reason = "copy-on-write replicated log mutated via Arc::make_mut"
)]
fn publish_entries(
    entries: &mut Arc<Vec<Arc<str>>>,
    cursor: &mut Option<MessageCursor>,
    session: &Session,
    mut send: impl FnMut(String),
) {
    let initial = cursor.is_none();
    let delta = session.message_delta(cursor.get_or_insert_default(), true);
    let messages = shared_messages(delta.messages.iter().map(|message| message.as_ref()));
    let startup_matches = initial
        && entries.len() <= messages.clone().count()
        && entries
            .iter()
            .zip(messages.clone())
            .all(|(old, new)| &**old == bounded_json(new).as_str());
    let skip = if startup_matches { entries.len() } else { 0 };
    if delta.reset && !startup_matches {
        send(frame::reset().to_string());
        *entries = Arc::default();
    }
    for message in messages.skip(skip) {
        let json: Arc<str> = Arc::from(bounded_json(message));
        send(frame::entry_json(entries.len(), &json));
        Arc::make_mut(entries).push(json);
    }
}

pub struct Host {
    /// Public room identifier, used internally to bind a frontend's lifecycle to this instance.
    room_id: String,
    socket: Socket,
    link: String,
    /// `None` for a read-only room: no link carries a write token, so no peer can be granted write.
    write_token: Option<[u8; WRITE_TOKEN_BYTES]>,
    allow_steering: bool,
    /// Bounded JSON of shareable archived messages, in order. This is the replicated log. Snapshot
    /// streams share this allocation; appends copy it only while a stream still reads the old one.
    #[expect(
        clippy::rc_buffer,
        reason = "copy-on-write replicated log mutated via Arc::make_mut"
    )]
    entries: Arc<Vec<Arc<str>>>,
    message_cursor: Option<MessageCursor>,
    guests: BTreeMap<u32, GuestPeer>,
    challenges: BTreeMap<u32, (String, Value)>,
    steering: Vec<Steer>,
    /// Local collab-directory record (user dir, record), kept current with the guest count.
    published: Option<(PathBuf, HostRecord)>,
    allow_answers: bool,
    question: Option<OpenQuestion>,
    next_question: u64,
}

/// Validate a challenge-bound proof without disclosing the write token.
pub fn write_grant(
    expected: Option<&[u8; WRITE_TOKEN_BYTES]>,
    challenge: &str,
    presented: Option<&str>,
) -> bool {
    match (expected, presented) {
        (Some(token), Some(proof)) => {
            secrets_equal(write_proof(token, challenge).as_bytes(), proof.as_bytes())
        }
        _ => false,
    }
}

impl Host {
    /// Open a room for `session`. `grant_write == false` creates a read-only room.
    pub fn start(
        relay_url: &str,
        allow_steering: bool,
        grant_write: bool,
        messages: Vec<Value>,
    ) -> Result<Self> {
        ensure!(
            !relay_url.trim().is_empty(),
            "set [collab].relay_url before hosting"
        );
        let origin = normalize_relay_origin(relay_url)?;
        let room_id = generate_room_id()?;
        let key = generate_room_key()?;
        let write_token = if grant_write {
            Some(generate_write_token()?)
        } else {
            None
        };
        let (room_key, host_public) = RoomKey::host(&key, &random_bytes::<32>()?)?;
        let link = format_link(
            relay_url,
            &room_id,
            &key,
            &host_public,
            write_token.as_ref().map(|t| &t[..]),
        )?;
        let socket = Socket::connect(SocketOptions {
            ws_url: format!("{origin}/r/{room_id}"),
            role: Role::Host,
            key: room_key,
        })?;
        let entries: Vec<Arc<str>> = shared_messages(messages.iter())
            .map(|message| Arc::from(bounded_json(message)))
            .collect();
        Ok(Self {
            room_id,
            socket,
            link,
            write_token,
            allow_steering,
            entries: Arc::new(entries),
            message_cursor: None,
            guests: BTreeMap::new(),
            challenges: BTreeMap::new(),
            steering: Vec::new(),
            published: None,
            allow_answers: false,
            question: None,
            next_question: 0,
        })
    }

    /// Offer this host's question prompts to writable guests (`[collab].allow_guest_answers`).
    /// A read-only room has no writable guests, so it never offers a question.
    #[must_use]
    pub fn with_guest_answers(mut self, allow: bool) -> Self {
        self.allow_answers = allow;
        self
    }

    /// Open a question for writable guests to answer. Returns its id, or `None` when guest
    /// answers are off. The caller polls [`Self::take_answer`] and must call
    /// [`Self::close_question`] however the prompt ends.
    pub fn offer_question(&mut self, title: &str, body: &str, options: &[&str]) -> Option<u64> {
        if !self.allow_answers || self.write_token.is_none() || options.is_empty() {
            return None;
        }
        self.next_question += 1;
        let id = self.next_question;
        let frame = json!({
            "t": "question",
            "id": id,
            "title": clip_middle(title, QUESTION_TITLE_BYTES),
            "body": clip_middle(body, QUESTION_BODY_BYTES),
            "options": options,
        });
        for (peer, guest) in &self.guests {
            if guest.writable {
                self.socket.send(&frame, *peer);
            }
        }
        self.question = Some(OpenQuestion {
            id,
            frame,
            options: options.len(),
            answer: None,
        });
        Some(id)
    }

    /// The guest answer to question `id`, if one arrived: option index and guest name.
    pub fn take_answer(&mut self, id: u64) -> Option<(usize, String)> {
        self.question
            .as_mut()
            .filter(|question| question.id == id)?
            .answer
            .take()
    }

    /// Withdraw question `id` from guests, whether it was answered locally, remotely or cancelled.
    pub fn close_question(&mut self, id: u64) {
        if self
            .question
            .as_ref()
            .is_none_or(|question| question.id != id)
        {
            return;
        }
        self.question = None;
        let closed = json!({"t": "question-closed", "id": id});
        for (peer, guest) in &self.guests {
            if guest.writable {
                self.socket.send(&closed, *peer);
            }
        }
    }

    pub(crate) fn room_id(&self) -> &str {
        &self.room_id
    }

    pub fn link(&self) -> &str {
        &self.link
    }

    pub fn is_read_only(&self) -> bool {
        self.write_token.is_none()
    }

    pub fn guest_count(&self) -> usize {
        self.guests.len()
    }

    /// Admitted peer identities and write grants, excluding transport challenges and keys.
    pub fn peers(&self) -> Vec<Value> {
        self.guests
            .iter()
            .map(|(id, guest)| json!({"id": id, "name": guest.name, "writable": guest.writable}))
            .collect()
    }

    /// Append messages archived since the last publish and broadcast them to every peer. A rewind
    /// that shrank or rewrote the archive resets every guest's log, then replays the current one.
    pub fn publish_new(&mut self, session: &Session) {
        publish_entries(
            &mut self.entries,
            &mut self.message_cursor,
            session,
            |text| {
                self.socket.send_text(text, 0);
            },
        );
    }

    /// Process pending relay events. Returns notices for the host transcript.
    pub fn pump(&mut self) -> Vec<String> {
        let mut notes = Vec::new();
        while let Some(event) = self.socket.try_event() {
            match event {
                SocketEvent::Frame {
                    peer, frame: msg, ..
                } => self.on_frame(peer, &msg, &mut notes),
                SocketEvent::Control(Control::PeerLeft(peer)) => {
                    self.challenges.remove(&peer);
                    if let Some(guest) = self.guests.remove(&peer) {
                        self.socket.drop_peer(peer);
                        notes.push(format!("{} left the collab session", guest.name));
                    }
                }
                SocketEvent::RoomRecreated => {
                    // The relay dropped every guest with the old room; they rejoin with new peer ids.
                    self.guests.clear();
                    self.challenges.clear();
                }
                SocketEvent::Closed {
                    reason,
                    will_reconnect,
                    ..
                } if !will_reconnect => {
                    notes.push(format!("Collab connection closed: {reason}"));
                }
                _ => {}
            }
        }
        self.refresh_registry();
        notes
    }

    /// Drain guest requests for the host agent, in arrival order.
    pub fn take_steering(&mut self) -> Vec<Steer> {
        std::mem::take(&mut self.steering)
    }

    /// Take one pending prompt without losing prompts behind it or consuming a pending abort.
    pub(crate) fn take_prompt(&mut self) -> Option<String> {
        let index = self
            .steering
            .iter()
            .position(|action| matches!(action, Steer::Prompt(_)))?;
        match self.steering.remove(index) {
            Steer::Prompt(text) => Some(text),
            Steer::Abort => unreachable!("selected a prompt"),
        }
    }

    /// Drain queued guest aborts for the running turn. Prompts stay queued for the main loop.
    /// Returns whether any abort was queued.
    pub fn take_aborts(&mut self) -> bool {
        let before = self.steering.len();
        self.steering.retain(|steer| *steer != Steer::Abort);
        self.steering.len() != before
    }

    pub fn stop(&self) {
        self.socket.send(&frame::bye("host stopped the session"), 0);
        self.socket.close();
        self.withdraw();
    }

    /// Publish this room to the local collab directory so `collab list` can show it. Metadata
    /// only: the link and keys are never written.
    pub fn publish(
        &mut self,
        user_dir: &Path,
        cwd: &str,
        session_id: &str,
        model: &str,
    ) -> Result<()> {
        let started_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64);
        let proc = crate::platform::procinfo::ProcId::current()
            .ok_or_else(|| anyhow::anyhow!("cannot record host process identity"))?;
        let record = HostRecord {
            id: format!("{}-{}", std::process::id(), rand::random::<u32>()),
            pid: std::process::id(),
            proc,
            session_id: session_id.to_owned(),
            cwd: cwd.to_owned(),
            model: model.to_owned(),
            read_only: self.is_read_only(),
            guests: self.guest_count(),
            started_ms,
        };
        registry::write(user_dir, &record)?;
        self.published = Some((user_dir.to_path_buf(), record));
        Ok(())
    }

    /// Rewrite the published record when the guest count changed. A failed write must not break
    /// the room, so the count simply stays stale until the next change.
    fn refresh_registry(&mut self) {
        let guests = self.guest_count();
        if let Some((user_dir, record)) = self.published.as_mut()
            && record.guests != guests
        {
            record.guests = guests;
            let _ = registry::write(user_dir, record);
        }
    }

    /// Remove this room's record from the local collab directory.
    fn withdraw(&self) {
        if let Some((user_dir, record)) = &self.published {
            registry::remove(&registry::dir(user_dir).join(format!("{}.json", record.id)));
        }
    }

    fn on_frame(&mut self, peer: u32, msg: &Value, notes: &mut Vec<String>) {
        match msg["t"].as_str() {
            Some("hello") => {
                if self.challenges.len() >= super::server::MAX_CONNECTIONS {
                    return;
                }
                let Ok(bytes) = random_bytes::<32>() else {
                    return;
                };
                let nonce = URL_SAFE_NO_PAD.encode(bytes);
                self.challenges.insert(peer, (nonce.clone(), msg.clone()));
                self.guests.remove(&peer);
                self.socket
                    .send(&json!({"t":"challenge","nonce":nonce}), peer);
            }
            Some("authenticate") => {
                if let Some((nonce, mut hello)) = self.challenges.remove(&peer) {
                    let writable =
                        write_grant(self.write_token.as_ref(), &nonce, msg["proof"].as_str());
                    hello["writable"] = json!(writable);
                    self.admit(peer, &hello, nonce, notes);
                }
            }
            Some("prompt") => {
                if !self
                    .guests
                    .get_mut(&peer)
                    .is_some_and(|guest| guest.authorize(self.write_token.as_ref(), msg))
                {
                    return;
                }
                if let Some(text) = msg["text"]
                    .as_str()
                    .map(str::trim)
                    .filter(|t| !t.is_empty())
                {
                    self.steer(peer, Steer::Prompt(text.to_owned()))
                }
            }
            Some("abort")
                if self
                    .guests
                    .get_mut(&peer)
                    .is_some_and(|guest| guest.authorize(self.write_token.as_ref(), msg)) =>
            {
                self.steer(peer, Steer::Abort);
            }
            Some("answer")
                if self
                    .guests
                    .get_mut(&peer)
                    .is_some_and(|guest| guest.authorize(self.write_token.as_ref(), msg)) =>
            {
                self.answer(peer, msg["text"].as_str().unwrap_or(""), notes);
            }
            _ => {}
        }
    }

    fn admit(&mut self, peer: u32, msg: &Value, challenge: String, notes: &mut Vec<String>) {
        if msg["proto"].as_u64() != Some(COLLAB_PROTO) {
            self.socket.send(
                &frame::error(&format!("protocol mismatch: host speaks v{COLLAB_PROTO}")),
                peer,
            );
            return;
        }
        let name = msg["name"]
            .as_str()
            .map(|n| n.trim().chars().take(NAME_MAX_CHARS).collect::<String>())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| format!("guest-{peer}"));
        let writable = msg["writable"].as_bool() == Some(true);
        self.socket.send(
            &json!({
                "t": "welcome",
                "proto": COLLAB_PROTO,
                "readOnly": !writable,
                "entryCount": self.entries.len(),
            }),
            peer,
        );
        let charge = SnapshotCharge {
            id: Arc::as_ptr(&self.entries) as usize,
            bytes: self.entries.iter().map(|entry| entry.len()).sum(),
        };
        if !self
            .socket
            .send_batch(snapshot_chunks(self.entries.clone()), charge, peer)
        {
            self.socket.send(
                &frame::error(
                    "the session history could not be queued for this guest; rejoin to retry",
                ),
                peer,
            );
        }
        let access = if writable { "" } else { " (read-only)" };
        let note = format!("{name} joined the collab session{access}");
        self.socket.send(&frame::notice(&note), 0);
        notes.push(note);
        self.guests.insert(
            peer,
            GuestPeer {
                name,
                writable,
                challenge,
                request_sequence: 0,
            },
        );
        if writable
            && let Some(question) = &self.question
            && question.answer.is_none()
        {
            self.socket.send(&question.frame, peer);
        }
    }

    /// Record the first in-range answer to the open question; refuse stale or invalid ones.
    fn answer(&mut self, peer: u32, text: &str, notes: &mut Vec<String>) {
        let Some(name) = self.guests.get(&peer).map(|guest| guest.name.clone()) else {
            return;
        };
        let parsed = text.split_once(':').and_then(|(id, choice)| {
            Some((id.parse::<u64>().ok()?, choice.parse::<usize>().ok()?))
        });
        let refusal = match (&mut self.question, parsed) {
            _ if !self.allow_answers => Some("guest answers are disabled on this host"),
            (Some(question), Some((id, choice)))
                if question.id == id && question.answer.is_none() && choice < question.options =>
            {
                question.answer = Some((choice, name.clone()));
                notes.push(format!("{name} answered the open question"));
                None
            }
            (Some(question), Some((id, choice)))
                if question.id == id && choice >= question.options =>
            {
                Some("that option does not exist")
            }
            _ => Some("that question is no longer open"),
        };
        if let Some(refusal) = refusal {
            self.socket.send(&frame::error(refusal), peer);
        }
    }

    fn steer(&mut self, peer: u32, action: Steer) {
        let Some(guest) = self.guests.get(&peer) else {
            return;
        };
        let writable = guest.writable;
        let label = match action {
            Steer::Prompt(_) => "prompt",
            Steer::Abort => "abort",
        };
        if !writable {
            self.socket.send(
                &frame::error(&format!("{label} is disabled on a read-only link")),
                peer,
            );
            return;
        }
        if !self.allow_steering {
            self.socket.send(
                &frame::error("guest steering is disabled on this host"),
                peer,
            );
            return;
        }
        if let Err(refusal) = queue_steer(&mut self.steering, action) {
            self.socket.send(&frame::error(&refusal.message()), peer);
        }
    }
}

#[cfg(test)]
mod tests;
