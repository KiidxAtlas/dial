//! What each session wrote, so sessions sharing a project do not credit themselves with it.
//!
//! Comparing the project before and after a shell command shows what changed, not who changed it.
//! Every session therefore publishes the files it wrote and the state it left them in as
//! `<checkpoint dir>/writes.json`. When a comparison finds a changed file, a claim another session
//! made since the comparison began, for exactly the state the file has now, means the change is
//! that session's.
//!
//! Tool writes are claimed before and after they happen. Shell changes are claimed when the
//! command ends, so when commands of two sessions overlap, the first to end keeps the change:
//! usually a short edit beside a long build. Claims are advisory and never block a write.
use super::revisions::{State, state_of};
use super::*;
use std::collections::{BTreeMap, HashMap};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const FILE: &str = "writes.json";
/// Newest claims kept per session.
const MAX_CLAIMS: usize = 1_000;
/// Claims older than this are dropped; a comparison spans at most one turn.
const MAX_AGE: Duration = Duration::from_secs(12 * 60 * 60);
/// A write announced this long before a comparison began may still land during it.
const OPEN_GRACE: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Claim {
    /// When a write was announced that has not settled yet, in Unix milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    open: Option<u64>,
    /// When the session last wrote the file, and the state it left.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    wrote: Option<(u64, String)>,
}

impl Claim {
    fn latest(&self) -> u64 {
        self.open
            .max(self.wrote.as_ref().map(|(at, _)| *at))
            .unwrap_or_default()
    }
}

/// This session's claims by absolute path.
#[derive(Default)]
pub(super) struct Claims(BTreeMap<String, Claim>);

fn millis(at: SystemTime) -> u64 {
    at.duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as u64)
}

fn describe(state: State) -> String {
    match state {
        State::Absent => "absent".into(),
        State::Present(digest) => digest.iter().map(|byte| format!("{byte:02x}")).collect(),
        State::Unavailable => "unavailable".into(),
    }
}

impl Claims {
    /// The claims a resumed session published earlier; an unreadable record starts empty.
    pub(super) fn load(dir: &Path) -> Self {
        Self(read(dir).unwrap_or_default())
    }

    /// Announce a write that is about to happen.
    pub(super) fn open(&mut self, path: &Path) {
        if let Some(path) = path.to_str() {
            self.0.entry(path.to_owned()).or_default().open = Some(millis(SystemTime::now()));
        }
    }

    /// Record the state this session left `path` in.
    pub(super) fn wrote(&mut self, path: &Path, state: State) {
        if let Some(path) = path.to_str() {
            let claim = self.0.entry(path.to_owned()).or_default();
            claim.open = None;
            claim.wrote = Some((millis(SystemTime::now()), describe(state)));
        }
    }

    /// An announced write changed nothing, so it claims nothing.
    pub(super) fn withdraw(&mut self, path: &Path) {
        let Some(path) = path.to_str() else { return };
        if let Some(claim) = self.0.get_mut(path) {
            claim.open = None;
            if claim.wrote.is_none() {
                self.0.remove(path);
            }
        }
    }

    /// Make the claims visible to other sessions. Best effort: without them another session may
    /// list one of these files as its own, which must not fail this session's work.
    pub(super) fn publish(&mut self, dir: &Path) {
        let oldest = millis(SystemTime::now()).saturating_sub(MAX_AGE.as_millis() as u64);
        self.0.retain(|_, claim| claim.latest() >= oldest);
        if self.0.len() > MAX_CLAIMS {
            let mut times: Vec<u64> = self.0.values().map(Claim::latest).collect();
            times.sort_unstable();
            let cutoff = times[times.len() - MAX_CLAIMS];
            self.0.retain(|_, claim| claim.latest() >= cutoff);
        }
        if let Ok(bytes) = serde_json::to_vec(&self.0) {
            let _ = crate::platform::atomic::write_volatile_entry(&dir.join(FILE), &bytes);
        }
    }
}

fn read(dir: &Path) -> Option<BTreeMap<String, Claim>> {
    serde_json::from_slice(&fs::read(dir.join(FILE)).ok()?).ok()
}

/// Claims other sessions of the project made since a moment.
pub(super) struct OtherWrites(HashMap<String, Vec<Claim>>);

impl OtherWrites {
    /// Read the claims beside `dir`, this session's checkpoint directory, made since `since`.
    pub(super) fn since(dir: &Path, since: SystemTime) -> Self {
        let earliest = since.checked_sub(OPEN_GRACE).unwrap_or(UNIX_EPOCH);
        let (since, earliest_open) = (millis(since), millis(earliest));
        let mut claims: HashMap<String, Vec<Claim>> = HashMap::new();
        let sessions = dir.parent().and_then(|parent| fs::read_dir(parent).ok());
        for session in sessions.into_iter().flatten().flatten() {
            let session = session.path();
            // Most sessions are long finished; their record's age rules them out unread.
            let recent = session != dir
                && fs::metadata(session.join(FILE))
                    .and_then(|meta| meta.modified())
                    .is_ok_and(|modified| modified >= earliest);
            if !recent {
                continue;
            }
            for (path, mut claim) in read(&session).unwrap_or_default() {
                claim.open = claim.open.filter(|at| *at >= earliest_open);
                claim.wrote = claim.wrote.filter(|(at, _)| *at >= since);
                if claim.open.is_some() || claim.wrote.is_some() {
                    claims.entry(path).or_default().push(claim);
                }
            }
        }
        Self(claims)
    }

    /// Whether another session left `path` in the state it has now, or is writing it.
    pub(super) fn explain(&self, path: &Path) -> bool {
        let Some(claims) = path.to_str().and_then(|path| self.0.get(path)) else {
            return false;
        };
        let current = describe(state_of(path).0);
        claims.iter().any(|claim| {
            claim.open.is_some()
                || claim
                    .wrote
                    .as_ref()
                    .is_some_and(|(_, state)| *state == current)
        })
    }
}

#[cfg(test)]
mod tests;
