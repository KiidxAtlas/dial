//! Opt-in structured trajectory recorder for UI world-model training.
//!
//! Records `(before_state, action, after_state, ax_delta, outcome)` steps into
//! a private directory (`trajectories.jsonl` + content-addressed `frames/<sha256>.png`).
//! Recording is opt-in and never writes inside a user's workspace or logs raw typed secrets.

use std::collections::{BTreeMap, HashMap};
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use dial_core::runtime::clock::unix_millis as now_epoch_ms;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::computer::desktop::{AxNode, AxSnapshot, DesktopWindow};
use crate::computer::verified::ActionOutcome;

pub const TRAJECTORY_SCHEMA_VERSION: u32 = 1;
pub const TRAJECTORY_DIR_ENV: &str = "DIAL_COMPUTER_TRAJECTORY_DIR";

/// Coarse irreversibility classification for a desktop action.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RiskClass {
    #[default]
    Safe,
    Reversible,
    Consequential,
    Destructive,
}

/// Integer bounding box in logical screen coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

/// Compact accessibility node projection stored in trajectory snapshots.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompactAxNode {
    pub ref_id: String,
    pub role: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    pub enabled: bool,
    pub focused: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounds: Option<Rect>,
}

impl From<&AxNode> for CompactAxNode {
    fn from(node: &AxNode) -> Self {
        Self {
            ref_id: node.ref_.clone(),
            role: node.role.clone(),
            title: node.title.clone(),
            value: node.value.clone(),
            enabled: node.enabled,
            focused: node.focused,
            selected: node.selected,
            bounds: match (node.x, node.y, node.width, node.height) {
                (Some(x), Some(y), Some(width), Some(height)) => Some(Rect {
                    x: x.round() as i32,
                    y: y.round() as i32,
                    width: width.max(0.0).round() as u32,
                    height: height.max(0.0).round() as u32,
                }),
                _ => None,
            },
        }
    }
}

/// Structured UI state observed before or after an action.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiStateSnapshot {
    pub captured_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_bounds: Option<Rect>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame_rel_path: Option<String>,
    #[serde(default)]
    pub ax_nodes: Vec<CompactAxNode>,
}

impl UiStateSnapshot {
    pub fn from_live(window: Option<&DesktopWindow>, ax: Option<&AxSnapshot>) -> Self {
        let nodes = ax
            .and_then(|snapshot| snapshot.nodes.as_ref())
            .map(|rows| {
                rows.iter()
                    .map(|row| CompactAxNode::from(&row.node))
                    .collect()
            })
            .unwrap_or_default();
        Self {
            captured_at_ms: now_epoch_ms(),
            window_id: window.map(|w| w.id.clone()),
            app: window.map(|w| w.app.clone()),
            window_title: window.map(|w| w.title.clone()),
            window_bounds: window.map(|w| Rect {
                x: w.x,
                y: w.y,
                width: w.width,
                height: w.height,
            }),
            frame_sha256: None,
            frame_rel_path: None,
            ax_nodes: nodes,
        }
    }
}

/// Single field change on an AX node present before and after an action.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AxNodeChange {
    pub ref_id: String,
    pub role: String,
    pub field: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
}

/// Structural diff between two [`UiStateSnapshot`]s.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AxDelta {
    #[serde(default)]
    pub added: Vec<CompactAxNode>,
    #[serde(default)]
    pub removed: Vec<String>,
    #[serde(default)]
    pub changed: Vec<AxNodeChange>,
    pub window_changed: bool,
    pub frame_changed: bool,
}

impl AxDelta {
    pub fn compute(before: &UiStateSnapshot, after: &UiStateSnapshot) -> Self {
        let before_map: HashMap<&str, &CompactAxNode> = before
            .ax_nodes
            .iter()
            .map(|n| (n.ref_id.as_str(), n))
            .collect();
        let after_map: BTreeMap<&str, &CompactAxNode> = after
            .ax_nodes
            .iter()
            .map(|n| (n.ref_id.as_str(), n))
            .collect();

        let mut added = Vec::new();
        let mut changed = Vec::new();
        for (ref_id, after_node) in &after_map {
            match before_map.get(ref_id) {
                None => added.push((*after_node).clone()),
                Some(before_node) => {
                    push_change(
                        &mut changed,
                        after_node,
                        "title",
                        before_node.title.clone(),
                        after_node.title.clone(),
                    );
                    push_change(
                        &mut changed,
                        after_node,
                        "value",
                        before_node.value.clone(),
                        after_node.value.clone(),
                    );
                    if before_node.enabled != after_node.enabled {
                        push_change(
                            &mut changed,
                            after_node,
                            "enabled",
                            Some(before_node.enabled.to_string()),
                            Some(after_node.enabled.to_string()),
                        );
                    }
                    if before_node.focused != after_node.focused {
                        push_change(
                            &mut changed,
                            after_node,
                            "focused",
                            Some(before_node.focused.to_string()),
                            Some(after_node.focused.to_string()),
                        );
                    }
                    if before_node.selected != after_node.selected {
                        push_change(
                            &mut changed,
                            after_node,
                            "selected",
                            before_node.selected.map(|v| v.to_string()),
                            after_node.selected.map(|v| v.to_string()),
                        );
                    }
                }
            }
        }

        let mut removed: Vec<String> = before
            .ax_nodes
            .iter()
            .filter(|n| !after_map.contains_key(n.ref_id.as_str()))
            .map(|n| n.ref_id.clone())
            .collect();
        removed.sort();

        let window_changed = before.window_id != after.window_id
            || before.app != after.app
            || before.window_title != after.window_title;
        let frame_changed = match (&before.frame_sha256, &after.frame_sha256) {
            (Some(a), Some(b)) => a != b,
            _ => false,
        };

        Self {
            added,
            removed,
            changed,
            window_changed,
            frame_changed,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.added.is_empty()
            && self.removed.is_empty()
            && self.changed.is_empty()
            && !self.window_changed
            && !self.frame_changed
    }
}

fn push_change(
    out: &mut Vec<AxNodeChange>,
    node: &CompactAxNode,
    field: &str,
    before: Option<String>,
    after: Option<String>,
) {
    if before != after {
        out.push(AxNodeChange {
            ref_id: node.ref_id.clone(),
            role: node.role.clone(),
            field: field.to_owned(),
            before,
            after,
        });
    }
}

/// Privacy-preserving action payload stored in a trajectory step.
/// Raw typed strings are omitted (`text_len` is kept instead) so credentials are never logged.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordedAction {
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub element_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub point: Option<(i32, i32)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_len: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_chord: Option<Vec<String>>,
    #[serde(default)]
    pub risk: RiskClass,
}

/// One `(before, action, after, delta, outcome)` training record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrajectoryRecord {
    pub schema_version: u32,
    pub session_id: String,
    pub step_index: u64,
    pub recorded_at_ms: u64,
    pub latency_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal: Option<String>,
    pub before: UiStateSnapshot,
    pub action: RecordedAction,
    pub after: UiStateSnapshot,
    pub delta: AxDelta,
    pub outcome: ActionOutcome,
    pub user_interrupted: bool,
    pub steered: bool,
}

/// Thread-safe, opt-in JSONL + deduplicated-frame trajectory recorder.
#[derive(Debug)]
pub struct TrajectoryRecorder {
    root: PathBuf,
    frames_dir: PathBuf,
    log: Mutex<File>,
    steps: AtomicU64,
}

impl TrajectoryRecorder {
    /// Open or create a trajectory dataset directory with private permissions.
    ///
    /// # Errors
    /// Returns an I/O error if the directory or `trajectories.jsonl` cannot be created.
    pub fn open(root: impl Into<PathBuf>) -> std::io::Result<Self> {
        let root = root.into();
        let frames_dir = root.join("frames");
        crate::platform::atomic::private_dir(&root).map_err(std::io::Error::other)?;
        crate::platform::atomic::private_dir(&frames_dir).map_err(std::io::Error::other)?;
        let log_path = root.join("trajectories.jsonl");
        let file = open_private_append(&log_path)?;
        Ok(Self {
            root,
            frames_dir,
            log: Mutex::new(file),
            steps: AtomicU64::new(0),
        })
    }

    /// Open a recorder if `DIAL_COMPUTER_TRAJECTORY_DIR` is set and non-empty.
    pub fn from_env() -> Option<Self> {
        let raw = std::env::var_os(TRAJECTORY_DIR_ENV)?;
        if raw.is_empty() {
            return None;
        }
        Self::open(PathBuf::from(raw)).ok()
    }

    /// Returns a process-shared recorder backed by `DIAL_COMPUTER_TRAJECTORY_DIR`,
    /// or `None` immediately (with zero disk I/O) when the variable is unset/empty.
    pub fn global_from_env() -> Option<std::sync::Arc<Self>> {
        static GLOBAL: Mutex<Option<(std::ffi::OsString, std::sync::Arc<TrajectoryRecorder>)>> =
            Mutex::new(None);
        let raw = std::env::var_os(TRAJECTORY_DIR_ENV)?;
        if raw.is_empty() {
            return None;
        }
        let mut guard = GLOBAL.lock();
        if let Some((cached_dir, recorder)) = guard.as_ref()
            && cached_dir == &raw
        {
            return Some(recorder.clone());
        }
        let recorder = std::sync::Arc::new(Self::open(PathBuf::from(&raw)).ok()?);
        *guard = Some((raw, recorder.clone()));
        Some(recorder)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn step_count(&self) -> u64 {
        self.steps.load(Ordering::Acquire)
    }

    /// Persist optional before/after PNGs (content-addressed by SHA-256) and append
    /// one JSON line to `trajectories.jsonl`.
    ///
    /// # Errors
    /// Returns an I/O error if frame storage or JSONL serialization/writing fails.
    pub fn record_step(
        &self,
        mut record: TrajectoryRecord,
        before_png: Option<&[u8]>,
        after_png: Option<&[u8]>,
    ) -> std::io::Result<TrajectoryRecord> {
        record.schema_version = TRAJECTORY_SCHEMA_VERSION;
        record.step_index = self.steps.fetch_add(1, Ordering::AcqRel);
        if record.recorded_at_ms == 0 {
            record.recorded_at_ms = now_epoch_ms();
        }
        if let Some(bytes) = before_png {
            let (hash, rel) = self.store_frame(bytes)?;
            record.before.frame_sha256 = Some(hash);
            record.before.frame_rel_path = Some(rel);
        }
        if let Some(bytes) = after_png {
            let (hash, rel) = self.store_frame(bytes)?;
            record.after.frame_sha256 = Some(hash);
            record.after.frame_rel_path = Some(rel);
        }
        record.delta = AxDelta::compute(&record.before, &record.after);

        let mut line = serde_json::to_string(&record)
            .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
        line.push('\n');

        let mut file = self.log.lock();
        file.write_all(line.as_bytes())?;
        file.flush()?;
        Ok(record)
    }

    fn store_frame(&self, bytes: &[u8]) -> std::io::Result<(String, String)> {
        let hash = sha256_hex(bytes);
        let rel = format!("frames/{hash}.png");
        let path = self.frames_dir.join(format!("{hash}.png"));
        if !path.exists() {
            let mut file = open_private_create(&path)?;
            file.write_all(bytes)?;
            file.flush()?;
        }
        Ok((hash, rel))
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

fn open_private_append(path: &Path) -> std::io::Result<File> {
    let mut options = OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    options.open(path)
}

fn open_private_create(path: &Path) -> std::io::Result<File> {
    let mut options = OpenOptions::new();
    options.create(true).write(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    options.open(path)
}

#[cfg(test)]
mod tests;
