//! Non-executable Git operations for the shared controller. The caller owns interactive review;
//! this layer publishes one reviewed index edit or one reviewed tree to an explicit branch.
use super::*;
use std::{
    ffi::OsStr,
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Read, Write},
};

const LIMIT: usize = 256 * 1024;
const INDEX_BYTES_LIMIT: u64 = 4 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(15);

/// Read only: the RPC caller constructs the fixed subcommand and its literal path/ref operands.
pub fn read(root: &Path, args: &[&str], cancel: &AtomicBool) -> Result<String, String> {
    read_index(root, args, None, cancel)
}

fn read_index(
    root: &Path,
    args: &[&str],
    index: Option<&Path>,
    cancel: &AtomicBool,
) -> Result<String, String> {
    let mut envs = vec![
        ("GIT_LITERAL_PATHSPECS", OsStr::new("1")),
        ("GIT_NO_REPLACE_OBJECTS", OsStr::new("1")),
        ("GIT_ALLOW_PROTOCOL", OsStr::new("")),
        ("GIT_NO_LAZY_FETCH", OsStr::new("1")),
    ];
    if let Some(index) = index {
        envs.push(("GIT_INDEX_FILE", index.as_os_str()));
    }
    let (ok, out, err) = run_streams_impl(
        Invocation {
            program: "git",
            args: &strings(args),
            root,
            timeout: TIMEOUT,
            hooks: Hooks::Off,
            envs: &envs,
            cancel,
            may_mutate: false,
        },
        true,
    )?;
    if ok {
        Ok(out)
    } else {
        Err(combine(out, err).trim().to_owned())
    }
}

/// Shared writes support regular checkouts only, not gitfiles, redirecting config, or an in-flight
/// Git workflow. The command further pins `GIT_DIR` and `GIT_WORK_TREE` to these coordinates.
pub fn check_checkout(root: &Path) -> Result<(), String> {
    let git = root.join(".git");
    if !std::fs::symlink_metadata(&git).is_ok_and(|meta| meta.is_dir())
        || !git.canonicalize().is_ok_and(|canonical| canonical == git)
    {
        return Err("Reviewed Git writes require a regular .git directory in the checkout".into());
    }
    for entry in [
        "HEAD",
        "config",
        "index",
        "packed-refs",
        "refs",
        "logs",
        "objects",
        "objects/info",
        "objects/pack",
    ] {
        match std::fs::symlink_metadata(git.join(entry)) {
            Ok(meta) if !meta.file_type().is_symlink() => {}
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            _ => return Err(format!("Cannot safely use .git/{entry}")),
        }
    }
    for state in [
        "MERGE_HEAD",
        "CHERRY_PICK_HEAD",
        "REVERT_HEAD",
        "REBASE_HEAD",
        "rebase-apply",
        "rebase-merge",
        "sequencer",
        "commondir",
        "objects/info/alternates",
    ] {
        if !std::fs::symlink_metadata(git.join(state))
            .is_err_and(|error| error.kind() == ErrorKind::NotFound)
        {
            return Err(format!("Reviewed Git writes do not support .git/{state}"));
        }
    }
    // Git writes loose objects beneath two-digit object directories. Do not let a
    // checkout redirect those writes via a symlink (or a directory junction).
    for entry in std::fs::read_dir(git.join("objects")).map_err(|error| error.to_string())? {
        let entry = entry.map_err(|error| error.to_string())?;
        let name = entry.file_name();
        if name
            .to_str()
            .is_some_and(|name| name.len() == 2 && name.bytes().all(|c| c.is_ascii_hexdigit()))
            && !(entry.file_type().is_ok_and(|kind| kind.is_dir())
                && entry
                    .path()
                    .canonicalize()
                    .is_ok_and(|path| path == entry.path()))
        {
            return Err("Redirected Git object storage is not supported".into());
        }
    }
    Ok(())
}

fn bounded_file(file: File, limit: u64) -> Result<Vec<u8>, String> {
    let meta = file.metadata().map_err(|error| error.to_string())?;
    if !meta.is_file() || meta.len() > limit {
        return Err("Reviewed Git requires a bounded, regular file".into());
    }
    let mut bytes = Vec::new();
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if bytes.len() as u64 > limit {
        return Err("File grew beyond the reviewed Git limit".into());
    }
    Ok(bytes)
}

/// Exact bytes (including flags and extensions) of the live index, or its absence.
pub struct IndexVersion {
    root: PathBuf,
    bytes: Option<Vec<u8>>,
}

impl IndexVersion {
    pub fn capture(root: &Path, cancel: &AtomicBool) -> Result<Self, String> {
        check_checkout(root)?;
        let bytes = match crate::platform::fs::open_beneath(root, Path::new(".git/index"), false) {
            Ok(file) => Some(bounded_file(file, INDEX_BYTES_LIMIT)?),
            Err(error) if error.kind() == ErrorKind::NotFound => None,
            Err(error) => return Err(error.to_string()),
        };
        let shared = execute(
            root,
            // The usual execute override disables split-index loading. For this read only,
            // inspect any existing shared-index link even when config disables the mode.
            &[
                "-c",
                "core.splitIndex=true",
                "rev-parse",
                "--shared-index-path",
            ],
            None,
            None,
            true,
            cancel,
        )?;
        // Enabling split-index inspection can yield an all-zero placeholder even for an
        // ordinary index. A nonzero shared-index id is the actual on-disk dependency.
        let shared = shared.trim_end();
        if !shared.is_empty()
            && !shared
                .rsplit_once("sharedindex.")
                .is_some_and(|(_, oid)| valid_oid(oid) && oid.bytes().all(|byte| byte == b'0'))
        {
            return Err("Reviewed Git writes do not support split indexes".into());
        }
        Ok(Self {
            root: root.to_owned(),
            bytes,
        })
    }

    /// Acquire Git's own exclusive lock before validation, not an application-local mutex.
    /// Never hold this lock while waiting for interactive input or model generation.
    pub fn lock(&self, cancel: &AtomicBool) -> Result<LockedIndex<'_>, String> {
        // Only retry exclusive creation, never replay the mutation. The snapshot is
        // still revalidated under the acquired lock below.
        let path = self.root.join(".git/index.lock");
        let mut delays = [10, 20, 40, 80, 100].into_iter();
        let file = loop {
            if cancel.load(std::sync::atomic::Ordering::Acquire) {
                return Err("Git index lock acquisition cancelled".into());
            }
            check_checkout(&self.root)?;
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(file) => break file,
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    let Some(ms) = delays.next() else {
                        return Err("Git index.lock is busy; check other writers and refresh the staged diff before retrying; do not delete the lock.".into());
                    };
                    std::thread::sleep(std::time::Duration::from_millis(ms));
                }
                Err(error) => return Err(format!("Could not acquire Git index.lock: {error}")),
            }
        };
        let locked = LockedIndex {
            version: self,
            path,
            file: Some(file),
            published: false,
        };
        if Self::capture(&self.root, cancel)?.bytes != self.bytes {
            return Err("The index changed while awaiting approval; no changes applied".into());
        }
        Ok(locked)
    }
}

pub struct LockedIndex<'a> {
    version: &'a IndexVersion,
    path: PathBuf,
    file: Option<File>,
    published: bool,
}

impl Drop for LockedIndex<'_> {
    fn drop(&mut self) {
        drop(self.file.take());
        if !self.published {
            let _ = fs::remove_file(&self.path);
        }
    }
}

impl LockedIndex<'_> {
    /// Apply against a byte-for-byte copy, preserving unrelated entries and flags. Git owns
    /// the private index's lock, while other Git writers are excluded from the live index.
    fn edit(
        mut self,
        cancel: &AtomicBool,
        edit: impl FnOnce(&Path, &Path) -> Result<(), String>,
    ) -> Result<(), String> {
        let root = &self.version.root;
        if !read_filter_drivers(root, cancel)?.is_empty() {
            return Err("Reviewed staging does not run or bypass executable filters".into());
        }
        let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
        let private = dir.path().join("index");
        if let Some(bytes) = &self.version.bytes {
            fs::write(&private, bytes).map_err(|error| error.to_string())?;
        }
        edit(root, &private)?;
        let bytes = bounded_file(
            File::open(private).map_err(|error| error.to_string())?,
            INDEX_BYTES_LIMIT,
        )?;
        let mut file = self.file.take().expect("new index lock has a file");
        file.write_all(&bytes)
            .and_then(|()| file.sync_all())
            .map_err(|error| error.to_string())?;
        drop(file);
        if cancel.load(std::sync::atomic::Ordering::Acquire) {
            return Err("Git index edit cancelled before publication".into());
        }
        fs::rename(&self.path, root.join(".git/index")).map_err(|error| error.to_string())?;
        self.published = true;
        Ok(())
    }

    pub fn apply_cached(
        self,
        patch: &str,
        reverse: bool,
        cancel: &AtomicBool,
    ) -> Result<(), String> {
        self.edit(cancel, |root, index| {
            let mut args = vec![
                "-c",
                "apply.ignoreWhitespace=no",
                "apply",
                "--cached",
                "--binary",
                "--whitespace=nowarn",
            ];
            if reverse {
                args.push("--reverse");
            }
            args.push("-");
            execute(root, &args, Some(patch), Some(index), true, cancel).map(drop)
        })
    }

    pub fn stage_untracked(self, file: &UntrackedFile, cancel: &AtomicBool) -> Result<(), String> {
        if self.version.root != file.root {
            return Err("The captured file belongs to another checkout".into());
        }
        self.edit(cancel, |root, index| {
            let oid = execute(
                root,
                &["hash-object", "-w", "--stdin", "--no-filters"],
                Some(&file.text),
                None,
                true,
                cancel,
            )?;
            let oid = oid.trim_end();
            if !valid_oid(oid) {
                return Err("Git did not return a blob id".into());
            }
            let entry = format!("{} {oid}\t{}\0", file.mode, file.path);
            execute(
                root,
                &["update-index", "-z", "--index-info"],
                Some(&entry),
                Some(index),
                true,
                cancel,
            )
            .map(drop)
        })
    }
}

/// The literal bytes to stage, captured without calling Git clean filters, following links,
/// traversing a directory selection, or writing an object before approval.
#[derive(PartialEq, Eq)]
pub struct UntrackedFile {
    root: PathBuf,
    path: String,
    mode: &'static str,
    text: String,
}

impl UntrackedFile {
    pub fn capture(
        root: &Path,
        path: &str,
        limit: usize,
        cancel: &AtomicBool,
    ) -> Result<Self, String> {
        if path.is_empty() || Path::new(path).components().any(|component| {
            !matches!(component, std::path::Component::Normal(name) if !name.to_string_lossy().eq_ignore_ascii_case(".git"))
        }) {
            return Err("Select one literal repository-relative file".into());
        }
        let untracked = read(
            root,
            &[
                "ls-files",
                "--others",
                "--exclude-standard",
                "-z",
                "--",
                path,
            ],
            cancel,
        )?;
        if untracked.strip_suffix('\0') != Some(path) {
            return Err("Select one non-ignored untracked file, not a directory".into());
        }
        let file =
            crate::platform::fs::open_beneath(root, Path::new(path), false).map_err(|error| {
                format!("Cannot open untracked file without following links: {error}")
            })?;
        let mode = "100644";
        #[cfg(unix)]
        let mode = {
            use std::os::unix::fs::PermissionsExt;
            if file
                .metadata()
                .map_err(|error| error.to_string())?
                .permissions()
                .mode()
                & 0o100
                != 0
            {
                "100755"
            } else {
                mode
            }
        };
        let bytes = bounded_file(file, limit.min(LIMIT) as u64)?;
        let text = String::from_utf8(bytes)
            .map_err(|_| "Untracked staging requires reviewable UTF-8 text")?;
        if text.contains(['\0', '\u{fffd}']) {
            return Err("Untracked staging requires reviewable UTF-8 text".into());
        }
        Ok(Self {
            root: root.to_owned(),
            path: path.to_owned(),
            mode,
            text,
        })
    }

    pub fn mode(&self) -> &str {
        self.mode
    }

    pub fn text(&self) -> &str {
        &self.text
    }
}

pub fn valid_oid(oid: &str) -> bool {
    matches!(oid.len(), 40 | 64) && oid.bytes().all(|c| c.is_ascii_hexdigit())
}

/// A temporary index with stage-0 entries captured from `ls-files --stage -z`.
/// No repository state is changed on construction.
pub struct CapturedIndex {
    root: PathBuf,
    dir: tempfile::TempDir,
}

impl CapturedIndex {
    pub fn from_entries(root: &Path, entries: &str, cancel: &AtomicBool) -> Result<Self, String> {
        let index = Self {
            root: root.to_owned(),
            dir: tempfile::tempdir().map_err(|error| error.to_string())?,
        };
        if !entries.is_empty() {
            // Only the private index is written. Use ordinary repository discovery here,
            // like the guarded reads, so read-only previews still work in linked worktrees.
            execute(
                root,
                &["update-index", "-z", "--index-info"],
                Some(entries),
                Some(&index.path()),
                false,
                cancel,
            )?;
        }
        Ok(index)
    }

    fn path(&self) -> PathBuf {
        self.dir.path().join("index")
    }

    pub fn read(&self, args: &[&str], cancel: &AtomicBool) -> Result<String, String> {
        read_index(&self.root, args, Some(&self.path()), cancel)
    }
}

/// Author and parent list of the exact commit selected for replacement.
pub struct Amend {
    root: PathBuf,
    tip: String,
    name: String,
    email: String,
    date: String,
    parents: Vec<String>,
}

impl Amend {
    pub fn capture(root: &Path, tip: &str, cancel: &AtomicBool) -> Result<Self, String> {
        if !valid_oid(tip) {
            return Err("Invalid commit id for amend".into());
        }
        // Read the raw commit headers rather than a history view: shallow history and
        // grafts can hide or replace parents in pretty-printed revision output.
        let record = execute(root, &["cat-file", "commit", tip], None, None, true, cancel)?;
        let (headers, _) = record.split_once("\n\n").ok_or("Invalid commit headers")?;
        let mut authors = headers
            .lines()
            .filter_map(|line| line.strip_prefix("author "));
        let author = authors.next().ok_or("Original commit has no author")?;
        let (identity, date) = author.rsplit_once("> ").ok_or("Invalid original author")?;
        let (name, email) = identity
            .rsplit_once(" <")
            .ok_or("Invalid original author")?;
        let (seconds, timezone) = date.split_once(' ').ok_or("Invalid original author date")?;
        let parents: Vec<_> = headers
            .lines()
            .filter_map(|line| line.strip_prefix("parent "))
            .map(str::to_owned)
            .collect();
        if parents.len() > 16
            || parents
                .iter()
                .enumerate()
                .any(|(i, oid)| !valid_oid(oid) || parents[..i].contains(oid))
            || authors.next().is_some()
            || seconds.is_empty()
            || !seconds.bytes().all(|b| b.is_ascii_digit())
            || !matches!(timezone.as_bytes(), [b'+' | b'-', digits @ ..] if digits.len() == 4 && digits.iter().all(u8::is_ascii_digit))
            || [name, email].into_iter().any(|field| {
                field.is_empty()
                    || field.trim() != field
                    || field.contains(['<', '>', '\u{fffd}'])
                    || field.chars().any(char::is_control)
            })
        {
            return Err("Original author or parents cannot be preserved by reviewed amend".into());
        }
        Ok(Self {
            root: root.to_owned(),
            tip: tip.to_owned(),
            name: name.to_owned(),
            email: email.to_owned(),
            date: format!("@{date}"),
            parents,
        })
    }

    pub fn parents(&self) -> &[String] {
        &self.parents
    }
}

impl LockedIndex<'_> {
    /// Write the same private index used for review, while still holding the live Git index lock.
    /// Compare-and-swap the explicit branch against the reviewed tip (also the parent for a new commit).
    pub fn commit_tree(
        self,
        branch: &str,
        tip: &str,
        index: &CapturedIndex,
        message: &str,
        amend: Option<&Amend>,
        cancel: &AtomicBool,
    ) -> Result<String, String> {
        let root = self.version.root.as_path();
        if index.root != root
            || amend.is_some_and(|original| original.root != root || original.tip != tip)
        {
            return Err("The captured index or commit belongs to another checkout or tip".into());
        }
        let relative = branch
            .strip_prefix("refs/heads/")
            .ok_or("Expected a local branch")?;
        if !valid_oid(tip)
            || relative.is_empty()
            || Path::new(relative)
                .components()
                .any(|part| !matches!(part, std::path::Component::Normal(_)))
        {
            return Err("Invalid reviewed branch or parent".into());
        }
        // Git follows intermediate directory symlinks on some layouts. Refuse redirected refs, including
        // symbolic branch refs, and use --no-deref for the actual compare-and-swap.
        check_ref_path(&root.join(".git"), branch)?;
        check_ref_path(&root.join(".git/logs"), branch)?;
        if std::fs::read(root.join(".git").join(branch)).is_ok_and(|data| data.starts_with(b"ref:"))
        {
            return Err("Symbolic branch refs are not supported".into());
        }
        check_ref_path(&root.join(".git/logs"), "HEAD")?;
        let tree = execute(
            root,
            &["write-tree"],
            None,
            Some(&index.path()),
            true,
            cancel,
        )?;
        let tree = tree.trim();
        if !valid_oid(tree) {
            return Err("Git did not return a tree id".into());
        }
        let mut args = vec!["commit-tree", "--no-gpg-sign", tree];
        if let Some(original) = amend {
            for parent in &original.parents {
                args.extend(["-p", parent]);
            }
        } else {
            args.extend(["-p", tip]);
        }
        args.extend(["-F", "-"]);
        let commit = execute_command(root, &args, Some(message), None, true, cancel, amend)?;
        let commit = commit.trim();
        if !valid_oid(commit) {
            return Err("Git did not return a commit id".into());
        }
        if read(
            root,
            &["symbolic-ref", "--no-recurse", "--quiet", "HEAD"],
            cancel,
        )?
        .trim_end()
            != branch
        {
            return Err("The checked-out branch changed while awaiting approval".into());
        }
        let reflog = if amend.is_some() {
            "commit (amend, dial shared)"
        } else {
            "commit (dial shared)"
        };
        execute(
            root,
            &[
                "update-ref",
                "--no-deref",
                "-m",
                reflog,
                branch,
                commit,
                tip,
            ],
            None,
            None,
            true,
            cancel,
        )
        .map_err(|error| {
            format!(
                "Branch update did not confirm success: {error}. Inspect {branch} before retrying."
            )
        })?;
        Ok(commit.to_owned())
    }
}

fn check_ref_path(base: &Path, branch: &str) -> Result<(), String> {
    let mut path = base.to_owned();
    for component in Path::new(branch).components() {
        path.push(component);
        match std::fs::symlink_metadata(&path) {
            Ok(meta) if meta.file_type().is_symlink() => {
                return Err("Redirected Git refs are not supported".into());
            }
            Ok(_) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => break,
            Err(error) => return Err(error.to_string()),
        }
    }
    Ok(())
}

fn execute(
    root: &Path,
    args: &[&str],
    input: Option<&str>,
    index: Option<&Path>,
    may_mutate: bool,
    cancel: &AtomicBool,
) -> Result<String, String> {
    execute_command(root, args, input, index, may_mutate, cancel, None)
}

fn execute_command(
    root: &Path,
    args: &[&str],
    input: Option<&str>,
    index: Option<&Path>,
    may_mutate: bool,
    cancel: &AtomicBool,
    amend: Option<&Amend>,
) -> Result<String, String> {
    if cancel.load(std::sync::atomic::Ordering::Acquire) {
        return Err("Git operation cancelled before starting".into());
    }
    if input.is_some_and(|input| input.len() > LIMIT) {
        return Err("Reviewed Git input exceeds the operation limit".into());
    }
    let mut command = Command::new("git");
    crate::tools::exec::sandbox::inherit_allowed_env(&mut command);
    command
        .current_dir(root)
        .args(hooks_off_args())
        .args(SAFE_GIT_ARGS)
        .args([
            "-c",
            "core.splitIndex=false",
            "-c",
            "maintenance.auto=false",
            "-c",
            "gc.auto=0",
        ])
        .args(args)
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env("GIT_ALLOW_PROTOCOL", "")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        });
    if may_mutate {
        command
            .env("GIT_DIR", root.join(".git"))
            .env("GIT_WORK_TREE", root);
    }
    if let Some(index) = index {
        command.env("GIT_INDEX_FILE", index);
    }
    if let Some(original) = amend {
        command
            .env("GIT_AUTHOR_NAME", &original.name)
            .env("GIT_AUTHOR_EMAIL", &original.email)
            .env("GIT_AUTHOR_DATE", &original.date);
    }
    let mut policy = crate::runtime::process::Policy::bounded(TIMEOUT, LIMIT);
    policy.may_mutate = may_mutate;
    policy.fail_on_output_limit = true;
    let output = crate::runtime::process::run_with_policy(
        command,
        input.map(|input| input.as_bytes().to_vec()),
        policy,
        cancel,
        &mut |_, _| {},
    )?;
    if !output.success() || output.output_incomplete || output.output_limited {
        return Err(output.failure("git", TIMEOUT));
    }
    Ok(output.stdout_text())
}
