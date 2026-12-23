//! Cross-session sharing of build and test results through the project run ledger.
//!
//! Before a check command (`cargo test`, `npm run build`, …) runs, the source tree is fingerprinted
//! from git: HEAD plus the content of every uncommitted or untracked file. When another live
//! session in this checkout already finished the exact command on that tree, its result is
//! returned once instead of compiling again; when it is still running, this session joins it and
//! receives the result as a notice. Asking again runs the command here. A shared result is a
//! peer's observation: it never counts as this session's own verification. A published result
//! requires the tree to be unchanged from the run's start to its end.
use crate::agent::*;
use crate::storage::coordination::{Participant, RunEntry, RunResult, RunStatus};
use sha2::{Digest as _, Sha256};
use std::process::Stdio;

const MAX_TRACKED: usize = 64;
const JOIN_POLL: Duration = Duration::from_secs(2);

#[derive(Default)]
pub(in crate::agent) struct State {
    /// The announced run of the bash call being dispatched now.
    current: Option<Pending>,
    /// Announced runs that moved to `bg`, keyed by job name.
    jobs: Vec<Pending>,
    /// (command, fingerprint) already answered from a peer once; the next identical call runs here.
    answered: Vec<(String, String)>,
    /// Peer runs this session joined; each is delivered once when it settles.
    joined: Vec<Pending>,
    last_mutations: u64,
    next_poll: Option<Instant>,
}

struct Pending {
    command: String,
    cwd: String,
    fingerprint: String,
    job: Option<String>,
}

impl Pending {
    fn matches(&self, source: Option<&Sha256>) -> bool {
        source.is_some_and(|source| {
            fingerprint_for(source, &self.command, &self.cwd) == self.fingerprint
        })
    }
}

fn push_bounded<T>(list: &mut Vec<T>, item: T) {
    if list.len() >= MAX_TRACKED {
        list.remove(0);
    }
    list.push(item);
}

/// The tree a `bash` call runs against; `None` for other tools or outside git.
/// Used to expire stale recovery feedback, never to grant access or verification credit.
pub(in crate::agent) fn shell_tree(workspace: &Workspace, call: &ToolCall) -> Option<String> {
    (call.name == "bash").then_some(())?;
    tree_fingerprint(
        workspace.root(),
        // Recovery already keys by normalized arguments. Raw quoting differences
        // must not look like changes to the checkout. Shared runs still bind argv.
        "",
        call.arguments["cwd"].as_str().unwrap_or_default(),
    )
}

/// Identity of `command` run in `cwd` against the current tree: HEAD and the content of every
/// changed or untracked file. `None` (no sharing) outside git or when any file cannot be hashed.
pub(in crate::agent) fn tree_fingerprint(root: &Path, command: &str, cwd: &str) -> Option<String> {
    Some(fingerprint_for(&source_digest(root)?, command, cwd))
}

// All checks in one poll compare against the same checkout snapshot, regardless of cwd.
fn source_digest(root: &Path) -> Option<Sha256> {
    let git = |args: &[&str]| -> Option<Vec<u8>> {
        let output = dial_core::platform::git::GitCommand::read_only(root)
            .args(args)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        output.status.success().then_some(output.stdout)
    };
    let head = git(&["rev-parse", "--verify", "--quiet", "HEAD"])?;
    // Porcelain paths are relative to the repository top, which may be above the workspace root.
    let top = git(&["rev-parse", "--show-toplevel"])?;
    let top = PathBuf::from(
        std::str::from_utf8(&top)
            .ok()?
            .trim_end_matches(['\n', '\r']),
    );
    let status = git(&[
        "status",
        "--porcelain=v1",
        "-z",
        "--untracked-files=all",
        "--no-renames",
    ])?;
    let mut paths = Vec::new();
    for entry in status
        .split(|byte| *byte == 0)
        .filter(|entry| !entry.is_empty())
    {
        paths.push(std::str::from_utf8(entry).ok()?.get(3..)?.to_owned());
    }
    let identity = verify::verification_receipts::source_identity(&top, &paths);
    if !identity.complete {
        return None;
    }
    let mut digest = Sha256::new();
    for field in [
        b"dial-shared-run-v1".as_slice(),
        head.trim_ascii(),
        identity.digest.as_bytes(),
    ] {
        digest.update((field.len() as u64).to_le_bytes());
        digest.update(field);
    }
    Some(digest)
}

fn fingerprint_for(source: &Sha256, command: &str, cwd: &str) -> String {
    let mut digest = source.clone();
    for field in [command.as_bytes(), cwd.as_bytes()] {
        digest.update((field.len() as u64).to_le_bytes());
        digest.update(field);
    }
    dial_core::hex(&digest.finalize())
}

use crate::runtime::clock::unix_secs as now;

/// Exit code from a `bg` completion label (`exited (exit code N)`); `None` for signals or errors.
fn completion_exit_code(text: &str) -> Option<i32> {
    text.strip_prefix("exited (exit code ")?
        .split(')')
        .next()?
        .parse()
        .ok()
}

pub(in crate::agent) fn shared_result_text(entry: &RunEntry) -> String {
    let status = match entry.status {
        RunStatus::Passed => "passed",
        RunStatus::Failed => "failed",
        RunStatus::Running => "running",
    };
    let exit = entry
        .exit_code
        .map(|code| format!(" (exit code {code})"))
        .unwrap_or_default();
    let ago = now().saturating_sub(entry.finished_unix.unwrap_or(entry.started_unix));
    let log = entry
        .artifact
        .as_ref()
        .map(|uri| format!(" Complete log: {uri}."))
        .unwrap_or_default();
    format!(
        "[Shared result, not run here: peer session {} ran `{}` on an identical source tree (same HEAD and uncommitted content) {ago}s ago and it {status}{exit}.{log}]\n{}\n[Run the same command again to execute it in this session. A shared result is a peer's observation, not this session's own verification.]",
        entry.session_id, entry.command, entry.summary
    )
}

/// Unlike the loose runner hints used for learning, a match here can suppress a launch.
/// Only accept literal foreground checks whose complete options fit the ledger identity.
fn plain_check(call: &ToolCall) -> Option<&str> {
    if call.name != "bash" || call.malformed_arguments {
        return None;
    }
    for (key, value) in call.arguments.as_object()? {
        match key.as_str() {
            "command" | "cwd" if value.is_string() => {}
            "background" | "pty" | "check" if value == false => {}
            _ => return None,
        }
    }
    let command = call.arguments["command"].as_str()?;
    // Keep the board's bounded, trimmed display identical to the lookup and withdrawal key.
    if command.len() > 1024
        || command.trim() != command
        || !command
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b" -_./:".contains(&b))
    {
        return None;
    }
    let words: Vec<_> = command.split_ascii_whitespace().collect();
    match words.as_slice() {
        ["cargo", "test" | "build" | "check" | "clippy", args @ ..]
            if args.iter().all(|arg| {
                !arg.starts_with('-')
                    || matches!(
                        *arg,
                        "-p" | "--package"
                            | "--lib"
                            | "--test"
                            | "--bin"
                            | "--tests"
                            | "--locked"
                            | "--workspace"
                            | "--all-targets"
                            | "--all-features"
                            | "--no-default-features"
                            | "--release"
                            | "--offline"
                            | "-q"
                            | "--quiet"
                    )
            }) =>
        {
            Some(command)
        }
        ["go", "test" | "vet", paths @ ..] | ["pytest", paths @ ..]
            if paths.iter().all(|path| !path.starts_with('-')) =>
        {
            Some(command)
        }
        ["npm" | "pnpm" | "yarn" | "bun" | "swift" | "dotnet", "test"]
        | ["npm", "run", "test" | "build" | "lint"]
        | ["make", "test" | "check" | "build"] => Some(command),
        _ => None,
    }
}

impl Agent<'_> {
    fn shareable_run(&self, call: &ToolCall) -> Option<(String, String, String)> {
        if self.hermetic {
            return None;
        }
        let command = plain_check(call)?;
        if self.grant.is_none() {
            self.coordination_participant()?;
        }
        let cwd = call.arguments["cwd"].as_str().unwrap_or_default();
        let fingerprint = tree_fingerprint(self.workspace.root(), command, cwd)?;
        Some((command.to_owned(), cwd.to_owned(), fingerprint))
    }

    /// Answer a check command from a peer's identical run, or announce this session's run.
    /// A worker shares through its owner's team board instead of the peer registry.
    pub(in crate::agent) fn shared_run_before(
        &mut self,
        call: &ToolCall,
        ui: &mut dyn crate::agent::Ui,
    ) -> Option<ToolOutput> {
        self.shared_runs.current = None;
        if self.grant.is_some() && !ui.owner().is_some_and(|owner| owner.0.live_coordination()) {
            return None;
        }
        let (command, cwd, fingerprint) = self.shareable_run(call)?;
        if self.grant.is_some() {
            let shared = ui
                .owner()?
                .0
                .check_before(&command, &fingerprint, &self.interrupt);
            if shared.is_none() {
                self.shared_runs.current = Some(Pending {
                    command,
                    cwd,
                    fingerprint,
                    job: None,
                });
            }
            return shared;
        }
        // The ledger has only one slot per owner and key. A second local launch must not
        // overwrite an adopted job's announcement, or its exit could settle the wrong run.
        if self
            .shared_runs
            .jobs
            .iter()
            .any(|run| run.command == command && run.fingerprint == fingerprint)
        {
            return None;
        }
        let key = (command.clone(), fingerprint.clone());
        let join = !self.shared_runs.answered.contains(&key);
        if let Some(entry) = self
            .coordination_participant()?
            .join_or_begin_run(self.session.id(), &command, &fingerprint, join)
            .ok()?
        {
            push_bounded(&mut self.shared_runs.answered, key);
            if entry.status == RunStatus::Running {
                push_bounded(
                    &mut self.shared_runs.joined,
                    Pending {
                        command: command.clone(),
                        cwd,
                        fingerprint,
                        job: None,
                    },
                );
                return Some(ToolOutput::ok(format!(
                    "[Not started: peer session {} is already running `{command}` on an identical source tree (started {}s ago). You receive its result when it finishes; continue independent work meanwhile. Run the same command again to run it here anyway.]",
                    entry.session_id,
                    now().saturating_sub(entry.started_unix)
                )));
            }
            let mut output = ToolOutput::ok(shared_result_text(&entry));
            output.is_error = entry.status == RunStatus::Failed;
            return Some(output);
        }
        self.shared_runs.current = Some(Pending {
            command,
            cwd,
            fingerprint,
            job: None,
        });
        None
    }

    /// Publish the announced run's result, or keep it pending when it moved to `bg`.
    pub(in crate::agent) fn shared_run_after(
        &mut self,
        output: &ToolOutput,
        ui: &mut dyn crate::agent::Ui,
    ) {
        let Some(mut run) = self.shared_runs.current.take() else {
            return;
        };
        if self.grant.is_none()
            && let Some(job) = output
                .data
                .as_ref()
                .and_then(|data| data["background_job"].as_str())
        {
            run.job = Some(job.to_owned());
            if self.shared_runs.jobs.len() >= MAX_TRACKED {
                let evicted = self.shared_runs.jobs.remove(0);
                self.publish_run(&evicted, None, "", None);
            }
            self.background.notices.push(format!(
                "[Check `{}` moved to job {job}. Use jobs.output or jobs.wait instead of launching it again. Continue independent work; edits may make its result stale.]", run.command
            ));
            self.shared_runs.jobs.push(run);
            return;
        }
        let exit = output
            .process_outcome()
            .filter(|process| process.started && !process.timed_out && !process.cancelled)
            .and_then(|process| process.exit_code);
        if let Some(owner) = ui.owner() {
            // A run moved to the background has no result to share yet.
            let settled = exit.filter(|_| {
                output
                    .data
                    .as_ref()
                    .is_none_or(|data| !data["background_job"].is_string())
                    && tree_fingerprint(self.workspace.root(), &run.command, &run.cwd).as_deref()
                        == Some(run.fingerprint.as_str())
            });
            owner
                .0
                .check_after(&run.command, &run.fingerprint, settled, &output.text);
            return;
        }
        let artifact = output
            .execution
            .output
            .as_ref()
            .and_then(|output| output.artifact.clone());
        self.publish_run(&run, exit, &output.text, artifact.as_deref());
    }

    /// A `bg` job finished; publish it when it was an announced run.
    pub(in crate::agent) fn shared_run_job_finished(
        &mut self,
        job: &str,
        label: &str,
        artifact: Option<&str>,
    ) {
        let Some(index) = self
            .shared_runs
            .jobs
            .iter()
            .position(|run| run.job.as_deref() == Some(job))
        else {
            return;
        };
        let run = self.shared_runs.jobs.remove(index);
        self.publish_run(&run, completion_exit_code(label), label, artifact);
    }

    fn publish_run(
        &mut self,
        run: &Pending,
        exit: Option<i32>,
        text: &str,
        artifact: Option<&str>,
    ) {
        let unchanged =
            exit.is_some() && run.matches(source_digest(self.workspace.root()).as_ref());
        if !unchanged
            && exit.is_some()
            && let Some(job) = &run.job
        {
            self.background.notices.push(format!("[Job {job} is not current verification: the source tree changed or could not be revalidated. Rerun `{}` on final edits if needed.]", run.command));
        }
        let Some(peers) = self.coordination_participant() else {
            return;
        };
        let result = exit.map(|exit_code| RunResult {
            exit_code,
            summary: text,
            artifact,
            unchanged,
        });
        let _ = peers.finish_run(&run.command, &run.fingerprint, result);
    }

    /// Deliver joined peer runs that settled since the last poll, at most every two seconds.
    pub(in crate::agent) fn poll_joined_runs(&mut self) {
        if (self.shared_runs.joined.is_empty() && self.shared_runs.jobs.is_empty())
            || self
                .shared_runs
                .next_poll
                .is_some_and(|at| Instant::now() < at)
        {
            return;
        }
        self.shared_runs.next_poll = Some(Instant::now() + JOIN_POLL);
        let mut state = std::mem::take(&mut self.shared_runs);
        if let Some(peers) = self.coordination_participant() {
            let notices = state.poll(peers, self.workspace.root(), self.step_checks.mutations);
            self.background.notices.extend(notices);
        }
        self.shared_runs = state;
    }
}

impl State {
    // An observed mismatch is final, even if a later edit restores identical bytes.
    // Withdraw the announcement, not the process: its log may still help diagnose the old revision.
    fn poll(&mut self, peers: &Participant, root: &Path, mutations: u64) -> Vec<String> {
        let edited = self.last_mutations != mutations;
        self.last_mutations = mutations;
        let source = std::cell::OnceCell::new();
        let current =
            |run: &Pending| run.matches(source.get_or_init(|| source_digest(root)).as_ref());
        let mut notices = Vec::new();
        if edited {
            self.jobs.retain(|run| {
                if current(run) {
                    return true;
                }
                let _ = peers.finish_run(&run.command, &run.fingerprint, None);
                notices.push(format!(
                    "[Job {}: source changed or could not be revalidated after edits. Output remains available, but won't be shared as current. Rerun `{}` on final edits if needed.]",
                    run.job.as_deref().unwrap_or_default(), run.command
                ));
                false
            });
        }
        self.joined.retain(|run| {
            let command = &run.command;
            let result = peers.shared_run(command, &run.fingerprint);
            let settled = matches!(&result, Ok(Some(entry)) if entry.status != RunStatus::Running);
            if (edited || settled) && !current(run) {
                notices.push(format!("[Stopped following peer check `{command}`: local source changed or could not be revalidated. Run it on final edits if needed.]"));
                return false;
            }
            match result {
                Ok(Some(entry)) if entry.status == RunStatus::Running => return true,
                Ok(Some(entry)) => notices.push(shared_result_text(&entry)),
                Ok(None) => notices.push(format!(
                    "[The peer run of `{command}` you joined ended without a shareable result (cancelled, timed out, or the tree changed during it). Run it here if you still need it.]"
                )),
                Err(_) => return true,
            }
            false
        });
        notices
    }
}

#[cfg(test)]
mod tests;
