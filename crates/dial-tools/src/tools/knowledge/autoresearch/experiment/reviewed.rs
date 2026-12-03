//! Reviewed changes use the experiment on this checkout, not the latest project-wide row.
use super::{current_branch, existing_db, run_checked};
use crate::tools::vcs::git::guarded_checkout_git;
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use sha2::{Digest, Sha256};
use std::{
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

pub const NOTES_MAX_BYTES: usize = 4096;

#[derive(serde::Deserialize)]
#[serde(tag = "change", rename_all = "snake_case", deny_unknown_fields)]
pub enum Change {
    ReplaceNotes { notes: String },
    Exit,
}

#[derive(PartialEq, Eq)]
struct Target {
    id: i64,
    name: String,
    branch: String,
    head: String,
    origin: String,
}

#[derive(PartialEq, Eq)]
struct Destination {
    oid: String,
    detached: bool,
}

enum Operation {
    ReplaceNotes { notes: String, prior: [u8; 32] },
    Exit(Destination),
}

pub struct Plan {
    target: Target,
    operation: Operation,
}

impl Plan {
    pub fn preview(root: &Path, state: &Path, change: Change, cancel: &AtomicBool) -> Result<Self> {
        check_cancel(cancel)?;
        let conn = existing_db(state, OpenFlags::SQLITE_OPEN_READ_ONLY)?
            .context("no stored autoresearch experiments")?;
        let tx = conn.unchecked_transaction()?;
        let target = target(root, &tx)?;
        let operation = match change {
            Change::ReplaceNotes { notes } => {
                ensure!(
                    notes.len() <= NOTES_MAX_BYTES
                        && !notes
                            .chars()
                            .any(|c| c.is_control() && !matches!(c, '\n' | '\t')),
                    "experiment notes must be at most {NOTES_MAX_BYTES} UTF-8 bytes and contain no control characters other than tabs and newlines"
                );
                Operation::ReplaceNotes {
                    notes,
                    prior: notes_revision(&tx, target.id)?,
                }
            }
            Change::Exit => {
                clean(root, cancel)?;
                Operation::Exit(destination(root, &target)?)
            }
        };
        check_cancel(cancel)?;
        Ok(Self { target, operation })
    }

    pub fn detail(&self) -> String {
        let Target {
            name,
            branch,
            origin,
            ..
        } = &self.target;
        match &self.operation {
            Operation::ReplaceNotes { notes, .. } => format!(
                "Replace the saved notes for {name:?} on {branch:?}? This overwrites the current notes. New notes (escaped):\n{notes:?}"
            ),
            Operation::Exit(destination) => format!(
                "Leave {name:?} on {branch:?} and switch to {origin:?} at {}? The experiment branch, notes and runs are kept. No checkout hooks or benchmark run.",
                destination.oid
            ),
        }
    }

    /// Recheck the reviewed experiment while holding the database write reservation. Git also
    /// enforces its own checkout safety; unrelated external Git processes do not take this lock.
    pub fn apply(self, root: &Path, state: &Path, cancel: &AtomicBool) -> Result<String> {
        check_cancel(cancel)?;
        let mut conn = existing_db(state, OpenFlags::SQLITE_OPEN_READ_WRITE)?
            .context("the reviewed experiment database no longer exists")?;
        conn.busy_timeout(std::time::Duration::from_millis(250))?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        ensure!(
            target(root, &tx)? == self.target,
            "the checked-out experiment changed; review again"
        );
        match self.operation {
            Operation::ReplaceNotes { notes, prior } => {
                ensure!(
                    notes_revision(&tx, self.target.id)? == prior,
                    "the saved notes changed; review again"
                );
                check_cancel(cancel)?;
                tx.execute(
                    "UPDATE experiment SET notes=?1 WHERE rowid=?2",
                    params![notes, self.target.id],
                )?;
                tx.commit()?;
                Ok("Experiment notes replaced.".into())
            }
            Operation::Exit(reviewed) => {
                clean(root, cancel)?;
                ensure!(
                    target(root, &tx)? == self.target
                        && destination(root, &self.target)? == reviewed,
                    "the checkout or return destination changed; review again"
                );
                check_cancel(cancel)?;
                let mut args = vec!["switch", "--no-guess", "--no-overwrite-ignore"];
                if reviewed.detached {
                    args.push("--detach");
                }
                args.extend(["--", &self.target.origin]);
                guarded_checkout_git(root, &args, true, None, cancel)
                    .map_err(anyhow::Error::msg)
                    .context("Git did not confirm exit; inspect the checkout before retrying")?;
                ensure!(
                    current_branch(root)? == self.target.origin
                        && git(root, &["rev-parse", "--verify", "HEAD"])? == reviewed.oid,
                    "the return destination moved during exit; inspect the checkout before retrying"
                );
                Ok(format!(
                    "Returned to {:?}. The experiment branch, notes and runs were kept.",
                    self.target.origin
                ))
            }
        }
    }
}

fn check_cancel(cancel: &AtomicBool) -> Result<()> {
    ensure!(
        !cancel.load(Ordering::SeqCst),
        "autoresearch operation cancelled before mutation"
    );
    Ok(())
}

fn git(root: &Path, args: &[&str]) -> Result<String> {
    Ok(run_checked(root, args, false)
        .map_err(anyhow::Error::msg)?
        .trim()
        .to_owned())
}

fn target(root: &Path, db: &Connection) -> Result<Target> {
    let branch = current_branch(root)?;
    ensure!(
        branch.starts_with("autoresearch/"),
        "check out the experiment branch first"
    );
    let head = git(root, &["rev-parse", "--verify", "HEAD"])?;
    // Older experiment databases without `origin` are valid for notes, but cannot safely exit.
    let has_origin: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('experiment') WHERE name='origin')",
        [],
        |r| r.get(0),
    )?;
    let origin_expr = if has_origin {
        "substr(origin,1,1025)"
    } else {
        "''"
    };
    let (id, name, origin): (i64, String, String) = db.query_row(
        &format!("SELECT rowid,substr(name,1,1025),{origin_expr} FROM experiment WHERE branch=?1 ORDER BY rowid DESC LIMIT 1"),
        [&branch], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    ).optional()?.context("no stored experiment matches this branch")?;
    ensure!(
        name.len() <= 1024 && branch.len() <= 1024 && origin.len() <= 1024,
        "stored experiment identity exceeds the review limit"
    );
    ensure!(
        current_branch(root)? == branch,
        "the checked-out branch changed; review again"
    );
    Ok(Target {
        id,
        name,
        branch,
        head,
        origin,
    })
}

fn notes_revision(db: &Connection, id: i64) -> Result<[u8; 32]> {
    // Bound older tool-written notes before loading them. Do not silently fingerprint a prefix.
    let notes: Option<Vec<u8>> = db.query_row(
        "SELECT CASE WHEN length(CAST(notes AS BLOB)) <= 65536 THEN CAST(notes AS BLOB) END FROM experiment WHERE rowid=?1",
        [id], |row| row.get(0),
    )?;
    Ok(
        Sha256::digest(notes.context("stored notes exceed the shared replacement limit (64 KiB)")?)
            .into(),
    )
}

fn clean(root: &Path, cancel: &AtomicBool) -> Result<()> {
    let top_level = git(root, &["rev-parse", "--show-toplevel"])?;
    ensure!(
        Path::new(&top_level).canonicalize()? == root.canonicalize()?,
        "autoresearch exit requires the repository root as the active workspace"
    );
    let status = guarded_checkout_git(
        root,
        &[
            "status",
            "--porcelain=v1",
            "--untracked-files=all",
            "--ignore-submodules=none",
        ],
        false,
        None,
        cancel,
    )
    .map_err(anyhow::Error::msg)?;
    ensure!(
        status.is_empty(),
        "leaving autoresearch needs a clean working tree"
    );
    Ok(())
}

fn destination(root: &Path, target: &Target) -> Result<Destination> {
    let origin = &target.origin;
    ensure!(
        !origin.is_empty() && origin != &target.branch,
        "no separate return destination was recorded; use Git directly"
    );
    let local_ref = format!("refs/heads/{origin}");
    if let Ok(oid) = git(root, &["show-ref", "--verify", "--hash", "--", &local_ref]) {
        return Ok(Destination {
            oid,
            detached: false,
        });
    }
    ensure!(
        matches!(origin.len(), 40 | 64) && origin.bytes().all(|b| b.is_ascii_hexdigit()),
        "the recorded local return branch no longer exists; use Git directly"
    );
    let oid = git(
        root,
        &[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{origin}^{{commit}}"),
        ],
    )?;
    ensure!(
        &oid == origin,
        "the detached return commit did not resolve exactly"
    );
    Ok(Destination {
        oid,
        detached: true,
    })
}
