//! Git status and diff probes, cached off the UI thread with a short time-to-live.

use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// A git call may never hold the interface hostage.
const GIT_TIMEOUT: Duration = Duration::from_secs(5);

const GIT_TTL: Duration = Duration::from_secs(5);
/// Whether a repository has a commit changes at most once in practice.
const HEAD_TTL: Duration = Duration::from_secs(60);

// ---------------------------------------------------------------------------
// Git and learning status, cached so a repaint never spawns a process.
// ---------------------------------------------------------------------------

/// Git status shown in the status line: (branch, optional `(ahead, behind, dirty)` counts).
type GitStatus = (String, Option<(u32, u32, u32)>);

/// Refresh optional status on a worker, keeping the last value while a query is pending.
pub(in crate::app) struct StatusCache<T> {
    pub(in crate::app) at: Option<Instant>,
    pub(in crate::app) worker: Option<JoinHandle<T>>,
    pub(in crate::app) value: T,
    /// The last worker panic, kept until reported; the previous value stays on screen meanwhile.
    pub(in crate::app) failure: Option<String>,
}

impl<T: Default> Default for StatusCache<T> {
    fn default() -> Self {
        Self {
            at: None,
            worker: None,
            value: T::default(),
            failure: None,
        }
    }
}

impl<T: Send + 'static> StatusCache<T> {
    /// The pending worker failure, once, so the caller can report it.
    pub(in crate::app) fn take_failure(&mut self) -> Option<String> {
        self.failure.take()
    }

    pub(in crate::app) fn refresh(
        &mut self,
        ttl: Duration,
        query: impl FnOnce() -> T + Send + 'static,
    ) {
        if self
            .worker
            .as_ref()
            .is_some_and(|worker| worker.is_finished())
        {
            match self.worker.take().map(JoinHandle::join) {
                Some(Ok(value)) => self.value = value,
                Some(Err(_)) => self.failure = Some("status worker panicked".into()),
                None => {}
            }
            self.at = Some(Instant::now());
        }
        if self.worker.is_some() || self.at.is_some_and(|at| at.elapsed() < ttl) {
            return;
        }
        self.at = Some(Instant::now());
        self.worker = std::thread::Builder::new()
            .name("dial-status".into())
            .spawn(query)
            .ok();
    }
}

#[derive(Default)]
pub(in crate::app) struct Git {
    pub(in crate::app) root: Option<Arc<Path>>,
    pub(in crate::app) cache: StatusCache<GitStatus>,
    pub(in crate::app) files: StatusCache<Vec<crate::ui::rail::FileDiff>>,
    pub(in crate::app) repository: StatusCache<Option<bool>>,
    /// Whether HEAD names a commit; read only while a suggestion depends on it.
    pub(in crate::app) commit: StatusCache<bool>,
}

impl Git {
    fn bind_root(&mut self, root: &Path) -> Option<Arc<Path>> {
        // The first paint may precede status initialization. An empty `git -C`
        // targets the launch directory, not the selected workspace.
        if root.as_os_str().is_empty() {
            return None;
        }
        if self.root.as_deref() != Some(root) {
            self.cache = StatusCache::default();
            self.files = StatusCache::default();
            self.repository = StatusCache::default();
            self.commit = StatusCache::default();
            self.root = Some(Arc::from(root));
        }
        self.root.clone()
    }

    pub(in crate::app) fn files(&mut self, root: &Path) -> Vec<crate::ui::rail::FileDiff> {
        let Some(root) = self.bind_root(root) else {
            return Vec::new();
        };
        self.files
            .refresh(GIT_TTL, move || changed_files(&root).unwrap_or_default());
        self.files.value.clone()
    }

    pub(in crate::app) fn read(&mut self, root: &Path) -> GitStatus {
        let Some(root) = self.bind_root(root) else {
            return GitStatus::default();
        };
        let repository_root = root.clone();
        self.repository.refresh(GIT_TTL, move || {
            Some(git_output(&repository_root, &["rev-parse", "--git-dir"]).is_some())
        });
        self.cache.refresh(GIT_TTL, move || {
            let branch = git_output(&root, &["symbolic-ref", "--quiet", "--short", "HEAD"])
                .map(|b| b.trim().to_owned())
                .filter(|b| !b.is_empty() && b != "HEAD");
            let counts = branch
                .as_ref()
                .and_then(|_| {
                    git_output(
                        &root,
                        &["status", "--porcelain=v1", "--untracked-files=normal"],
                    )
                })
                .map(|out| parse_status(&out));
            (branch.unwrap_or_default(), counts)
        });
        self.cache.value.clone()
    }
}

impl Git {
    /// Facts for the suggested prompt, from the status last read by [`Git::read`]. `None` until
    /// both reads have finished, so an early paint never offers a guess.
    pub(in crate::app) fn suggestion_facts(
        &mut self,
        root: &Path,
    ) -> Option<super::suggestion::GitFacts> {
        let root = self.bind_root(root)?;
        let known = self.commit.at.is_some();
        self.commit
            .refresh(HEAD_TTL, move || super::suggestion::has_commit(&root));
        if !known || (self.commit.worker.is_some() && !self.commit.value) {
            return None;
        }
        let counts = self.cache.value.1?;
        Some(super::suggestion::GitFacts::from_counts(
            counts,
            self.commit.value,
        ))
    }
}

/// The workspace snapshot used by both the terminal rail and native RPC.
pub(crate) fn changed_files(root: &Path) -> anyhow::Result<Vec<crate::ui::rail::FileDiff>> {
    use crate::ui::rail::FileDiff;

    let new_file = |path: &str| FileDiff {
        path: path.into(),
        untracked: true,
        ..Default::default()
    };
    let mut files = if let Some(diff) = git_output(
        root,
        &[
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--numstat",
            "-z",
            "HEAD",
        ],
    ) {
        parse_file_diffs(&diff)
    } else if git_output(root, &["rev-parse", "--verify", "HEAD"]).is_none() {
        // An unborn repository still has an index; staged files have no baseline counts.
        git_output(root, &["ls-files", "-z"])
            .ok_or_else(|| anyhow::anyhow!("could not read the Git index"))?
            .split('\0')
            .filter(|path| !path.is_empty())
            .map(new_file)
            .collect()
    } else {
        anyhow::bail!("could not read the Git diff against HEAD");
    };
    let untracked = git_output(root, &["ls-files", "--others", "--exclude-standard", "-z"])
        .ok_or_else(|| anyhow::anyhow!("could not list untracked Git files"))?;
    files.extend(
        untracked
            .split('\0')
            .filter(|path| !path.is_empty())
            .map(new_file),
    );
    files.sort_by(|a, b| a.path.cmp(&b.path));
    files.dedup_by(|a, b| a.path == b.path);
    Ok(files)
}

/// (staged, modified, untracked) from `git status --porcelain=v1`.
pub(in crate::app) fn parse_status(output: &str) -> (u32, u32, u32) {
    let (mut staged, mut modified, mut untracked) = (0, 0, 0);
    for line in output.lines() {
        let mut chars = line.chars();
        let (x, y) = (chars.next().unwrap_or(' '), chars.next().unwrap_or(' '));
        if x == '?' && y == '?' {
            untracked += 1;
            continue;
        }
        if x != ' ' && x != '?' {
            staged += 1;
        }
        if y != ' ' && y != '?' {
            modified += 1;
        }
    }
    (staged, modified, untracked)
}

pub(in crate::app) fn parse_file_diffs(output: &str) -> Vec<crate::ui::rail::FileDiff> {
    let mut fields = output.split('\0');
    let mut out = Vec::new();
    while let Some(field) = fields.next() {
        let mut parts = field.splitn(3, '\t');
        let (Some(added), Some(removed), Some(path)) = (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let path = if path.is_empty() {
            let _old = fields.next();
            fields.next().unwrap_or("")
        } else {
            path
        };
        if !path.is_empty() {
            out.push(crate::ui::rail::FileDiff {
                path: path.into(),
                added: added.parse().ok(),
                removed: removed.parse().ok(),
                untracked: false,
            });
        }
    }
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out
}

/// Subcommands that never convert worktree files, so no filter driver can run for them.
const NO_FILTER_SUBCOMMANDS: &[&str] = &["rev-parse", "symbolic-ref", "ls-files", "ls-tree"];

pub(in crate::app) fn git_output(root: &Path, args: &[&str]) -> Option<String> {
    use std::io::ErrorKind;
    // Repository config is untrusted and this read runs outside any sandbox: subcommands that
    // convert worktree files (`status`, `diff`, `hash-object`) run with every configured filter
    // driver disabled, and are skipped when one cannot be disabled.
    let filters_off = if args
        .first()
        .is_some_and(|sub| NO_FILTER_SUBCOMMANDS.contains(sub))
    {
        Vec::new()
    } else {
        crate::tools::vcs::git::filters_off_args(root, &std::sync::atomic::AtomicBool::new(false))
            .ok()?
    };
    let mut command = Command::new("git");
    command
        .args([
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.untrackedCache=false",
        ])
        .args(&filters_off)
        .arg("-C")
        .arg(root)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut group = crate::tools::exec::shell::ProcessGroup::new(
        crate::platform::process::spawn_group(&mut command).ok()?,
    );
    let mut stdout = group.take_stdout()?;
    crate::platform::io::set_nonblocking(&stdout).ok()?;
    // This already runs on a status worker. Drain here while checking the
    // deadline, rather than waiting for exit with a potentially full pipe.
    let deadline = Instant::now() + GIT_TIMEOUT;
    let mut cleanup = None;
    let mut bytes = Vec::new();
    let mut buffer = [0u8; 16 * 1024];
    let mut eof = false;
    loop {
        for _ in 0..16 {
            match crate::platform::io::read_nonblocking(&mut stdout, &mut buffer) {
                Ok(0) => {
                    eof = true;
                    break;
                }
                Ok(count) => bytes.extend_from_slice(&buffer[..count]),
                Err(error) if error.kind() == ErrorKind::WouldBlock => break,
                Err(error) if error.kind() == ErrorKind::Interrupted => continue,
                Err(_) => return None,
            }
        }
        let now = Instant::now();
        if group.exited().ok()? {
            group.terminate();
            let until = cleanup.get_or_insert(now + Duration::from_millis(300));
            if eof {
                break;
            }
            if now >= *until {
                return None;
            }
        } else if now >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let status = group.wait().ok()?;
    if status.success() {
        String::from_utf8(bytes).ok()
    } else {
        None
    }
}
