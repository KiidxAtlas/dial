//! The `git` tool: structured git, jj (jujutsu) and GitHub (`gh`) operations.
//!
//! Every action builds a fixed argument vector (no shell), validates refs and paths, and runs
//! with fsmonitor, external diff drivers, textconv and pagers switched off, because repository
//! configuration is untrusted. Approved commits/pushes honour the repository's hooks and signing
//! unless `git.bypass_hooks` is set, which the output then says. Reads need no approval;
//! anything that changes the repository or reaches the network does, except the read-only `gh`
//! queries (`pr_view`, `pr_checks`, `issue_view`), which are in `READS` and run unapproved. There
//! is deliberately no force-push, reset, clean, rebase or checkout of paths: those stay with
//! `bash`.
use super::gh_common::clip_with_hint;
pub mod reviewed;
mod worktree_carry;
mod worktree_manage;
use crate::config::types::Config;
use crate::tools::integrations::ext::{Tool, ToolContext, ToolEvent};
use crate::tools::{ToolOutput, Workspace, opt_bool, opt_str, opt_u64, req_str, tool_schema};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, atomic::AtomicBool},
    time::Duration,
};
pub use worktree_carry::worktree_add_guarded_carry;
pub use worktree_manage::{NewWorktree, plan_worktree, removable_worktree};
pub(in crate::tools::vcs) use worktree_manage::{free_worktree_beside, worktree_beside};

/// Hard ceiling on captured bytes; pipes are still drained past it so git never sees SIGPIPE.
const MAX_CAPTURE: usize = 64 * 1024 * 1024;
const MAX_MESSAGE: usize = 8 * 1024;
const LOCAL_TIMEOUT: Duration = Duration::from_secs(60);
const NETWORK_TIMEOUT: Duration = Duration::from_secs(120);
const HOOKS_SKIPPED: &str =
    "[repository hooks and commit signing were skipped because git.bypass_hooks = true]";

const DESCRIPTION: &str = "Inspect or change Git/jj repositories. Reads need no approval; writes do. Use cwd for a sub-repo. \
Git commits staged changes unless all=true. branch_create switches branches. Push never forces. \
In .jj repos status/diff/log/commit use jj unless vcs=git; jj has no staging. GitHub requires gh. \
Hooks and signing apply unless git.bypass_hooks is set. Status may sample files; use read for linked full output. \
Use reflog for lost work. For other operations use shell under normal approval.";

#[derive(Default)]
pub struct Git {
    bypass_hooks: bool,
}

pub fn tools(config: &Config) -> Vec<Arc<dyn Tool>> {
    vec![Arc::new(Git {
        bypass_hooks: config.git.bypass_hooks,
    })]
}

const READS: &[&str] = &[
    "status",
    "diff",
    "log",
    "reflog",
    "show",
    "blame",
    "branches",
    "stash_list",
    "stash_show",
    "tags",
    "remotes",
    "rev_parse",
    "pr_view",
    "pr_checks",
    "issue_view",
];

/// Ref, remote and branch names: conservative, never an option.
fn valid_ref(text: &str) -> Result<&str, String> {
    let ok = !text.is_empty()
        && text.len() <= 200
        && !text.starts_with('-')
        && !text.contains("..")
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._/@{}^~-".contains(c));
    if ok {
        Ok(text)
    } else {
        Err(format!("invalid ref name {text:?}"))
    }
}

/// Valid `git show` target: either a ref (`HEAD~1`) or a workspace-relative `<ref>:<path>`.
fn valid_show_target(text: &str) -> Result<(&str, bool), String> {
    if let Some((rev, path)) = text.split_once(':') {
        valid_ref(rev)?;
        let ok = !path.is_empty()
            && path.len() <= 500
            && !path.starts_with('/')
            && !path.starts_with('-')
            && !path.contains('\0')
            && !path.chars().any(char::is_control)
            && !Path::new(path)
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir));
        if ok {
            return Ok((text, true));
        }
        return Err(format!("invalid show path in {text:?}"));
    }
    valid_ref(text).map(|r| (r, false))
}
/// One ref or a two-ref range (`a..b` / `a...b`), never an option.
fn valid_rev_range(text: &str) -> Result<&str, String> {
    if let Some((a, b)) = text.split_once("...") {
        valid_ref(a)?;
        valid_ref(b)?;
        return Ok(text);
    }
    if let Some((a, b)) = text.split_once("..") {
        valid_ref(a)?;
        valid_ref(b)?;
        return Ok(text);
    }
    valid_ref(text)
}

/// Short non-empty query string (`grep` / `author`), never containing NUL or control chars.
fn valid_query<'a>(text: &'a str, field: &str) -> Result<&'a str, String> {
    if text.is_empty() || text.len() > 200 || text.chars().any(char::is_control) {
        return Err(format!("invalid {field} filter"));
    }
    Ok(text)
}

fn number(args: &Value) -> Result<String, String> {
    let n = opt_u64(args, "number")?.ok_or("missing required argument \"number\"")?;
    Ok(n.to_string())
}

fn paths(ws: &Workspace, root: &Path, args: &Value) -> Result<Vec<String>, String> {
    if let Some(list) = args.get("paths").and_then(Value::as_array) {
        if list.is_empty() || list.len() > 200 {
            return Err("`paths` needs 1..200 entries".into());
        }
        return list
            .iter()
            .map(|p| {
                one_path(
                    ws,
                    root,
                    p.as_str().ok_or("`paths` entries must be strings")?,
                )
            })
            .collect();
    }
    if let Some(single) = opt_str(args, "path")? {
        return Ok(vec![one_path(ws, root, single)?]);
    }
    Err("missing required array argument \"paths\"".into())
}

fn optional_paths(ws: &Workspace, root: &Path, args: &Value) -> Result<Vec<String>, String> {
    let list = args.get("paths").is_some_and(|v| !v.is_null());
    if list && opt_str(args, "path")?.is_some() {
        return Err("use either `path` or `paths`, not both".into());
    }
    if let Some(single) = opt_str(args, "path")? {
        return Ok(vec![one_path(ws, root, single)?]);
    }
    if list {
        return paths(ws, root, args);
    }
    Ok(Vec::new())
}

fn status_paths(ws: &Workspace, root: &Path, args: &Value) -> Result<Vec<String>, String> {
    let path = opt_str(args, "path")?;
    if let Some(list) = args.get("paths").filter(|v| !v.is_null()) {
        if path.is_some() {
            return Err("status accepts either `path` or `paths`, not both".into());
        }
        if list
            .as_array()
            .is_some_and(|items| items.iter().any(|v| v.as_str() == Some("")))
        {
            return Err("`paths` entries must not be empty".into());
        }
    }
    if path == Some("") {
        return Err("`path` must not be empty".into());
    }
    optional_paths(ws, root, args)
}

/// Workspace-confined repository directory (`cwd`/`repo`, nested repo from `paths[0]`/`path`
/// when workspace root is not a git repo, or workspace root when omitted).
fn repo_root(ws: &Workspace, args: &Value) -> Result<PathBuf, String> {
    if let Some(cwd) = opt_str(args, "cwd")?.or(opt_str(args, "repo")?) {
        let abs = ws.resolve(cwd)?;
        if !abs.is_dir() {
            return Err(format!("cwd {cwd:?} is not an existing directory"));
        }
        return Ok(abs);
    }
    let root = ws.root().to_path_buf();
    let has_git = |dir: &Path| dir.join(".git").exists();
    // If the workspace root (or an ancestor) is already a git repo, use it directly.
    if root.ancestors().any(has_git) {
        return Ok(root);
    }
    // Otherwise, if paths[0] or path points inside a nested git repo under the workspace, use that repo root.
    let first_path = args
        .get("paths")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(Value::as_str)
        .or_else(|| args.get("path").and_then(Value::as_str));
    if let Some(candidate) = first_path
        && let Ok(abs) = ws.resolve(candidate)
    {
        let start = if abs.is_dir() {
            abs.as_path()
        } else {
            abs.parent().unwrap_or(abs.as_path())
        };
        for ancestor in start.ancestors() {
            if !ancestor.starts_with(&root) {
                break;
            }
            if has_git(ancestor) {
                return Ok(ancestor.to_path_buf());
            }
        }
    }
    Ok(root)
}

/// A workspace-confined path as a `root`-relative string, never an option.
/// When `root` is a sub-repository (`cwd`), accepts either repo-relative or workspace-relative paths.
fn one_path(ws: &Workspace, root: &Path, input: &str) -> Result<String, String> {
    let abs = if root == ws.root() || Path::new(input).is_absolute() {
        ws.resolve(input)?
    } else if let Ok(from_ws) = ws.resolve(input)
        && from_ws.starts_with(root)
    {
        from_ws
    } else {
        let candidate = root.join(input);
        ws.resolve(&candidate.to_string_lossy())?
    };
    let rel = abs
        .strip_prefix(root)
        .map_err(|_| format!("path {input:?} is outside the repository directory"))?;
    let text = rel.to_string_lossy().into_owned();
    Ok(if text.is_empty() { ".".into() } else { text })
}

/// Hook/signing-sensitive invocation: whether repository hooks may run for this call.
#[derive(Clone, Copy, PartialEq)]
enum Hooks {
    Off,
    // Shared controller worktree writes never grant execution of repository programs.
    Guarded,
    Repository,
}

pub use dial_core::platform::git::hooks_off_args;

const SAFE_GIT_ARGS: &[&str] = &[
    "-c",
    "core.fsmonitor=false",
    "-c",
    "core.pager=cat",
    "-c",
    "protocol.ext.allow=never",
    "-c",
    "log.showSignature=false",
    "--no-pager",
];

/// Common Git overrides for fsmonitor, pager, external protocols and signature display.
/// This alone is not the host-read boundary: reads must also inspect executable configuration
/// and clean the environment, as [`run_read`] and [`run_checked`] do.
pub fn safe_git_args() -> &'static [&'static str] {
    SAFE_GIT_ARGS
}

fn combine(out: String, err: String) -> String {
    if err.trim().is_empty() {
        out
    } else if out.trim().is_empty() {
        err
    } else {
        format!("{out}\n{err}")
    }
}

/// One bounded external command: program, arguments, working root, time limit and guards.
struct Invocation<'a> {
    program: &'a str,
    args: &'a [String],
    root: &'a Path,
    timeout: Duration,
    hooks: Hooks,
    envs: &'a [(&'a str, &'a std::ffi::OsStr)],
    cancel: &'a AtomicBool,
    may_mutate: bool,
}

/// Query effective configuration using Git itself (including includes and worktree config).
/// Do not assume a read subcommand avoids worktree conversion: even history queries can depend
/// on configuration or formatting. Disable clean/smudge/process filters on every read; keep
/// refusing text-conversion drivers, in addition to explicit `--no-textconv` on patch-capable reads.
fn read_filter_drivers(root: &Path, cancel: &AtomicBool) -> Result<Vec<String>, String> {
    let active =
        inspect_filter_config(filter_config_query(root, FILTER_OR_TEXTCONV_CONFIG), cancel)?;
    let mut drivers = Vec::new();
    let mut refused = Vec::new();
    for key in active {
        match filter_driver(&key) {
            Some(driver) => {
                if !drivers.contains(&driver) {
                    drivers.push(driver);
                }
            }
            None => refused.push(key),
        }
    }
    if !refused.is_empty() {
        // Name the keys (never their commands) so the refusal is actionable.
        return Err(format!(
            "host-side Git inspection refused because executable text-conversion or filter configuration Dial cannot disable is present ({}); Dial never runs those programs on this read path. Use approved sandboxed bash when the converted view matters",
            refused.join(", ")
        ));
    }
    Ok(drivers)
}

/// The driver name of a `filter.<name>.(clean|smudge|process)` key that can be overridden
/// safely with `-c`; `None` for text-conversion keys and names `-c` cannot express.
fn filter_driver(key: &str) -> Option<String> {
    let rest = key.strip_prefix("filter.")?;
    let (name, field) = rest.rsplit_once('.')?;
    (matches!(field, "clean" | "smudge" | "process")
        && !name.is_empty()
        && !name.contains(['=', '\0', '\n']))
    .then(|| name.to_owned())
}

/// `-c` overrides that disable the named filter drivers for one Git invocation. An empty
/// command disables a driver, and `required=false` lets Git read the file unconverted.
fn disabled_filter_args(drivers: &[String]) -> Vec<String> {
    drivers
        .iter()
        .flat_map(|name| {
            ["clean", "smudge", "process"]
                .iter()
                .map(move |field| format!("filter.{name}.{field}="))
                .chain(std::iter::once(format!("filter.{name}.required=false")))
        })
        .flat_map(|setting| ["-c".to_owned(), setting])
        .collect()
}

fn disabled_filter_note(drivers: &[String]) -> String {
    format!(
        "[filter drivers not run on this read: {}. Files they track are compared unconverted, so they may appear modified or show raw content; run git through approved bash when the converted view matters]",
        drivers.join(", ")
    )
}

/// `-c` overrides that disable every configured clean/smudge/process filter driver at `root`.
/// For host-side Git reads outside this module (the status probe, `@diff`): commands such as
/// `status`, `diff` and `hash-object` convert worktree files, and a repository-configured filter
/// is a program that would run outside any sandbox. Errors when a configured driver name cannot
/// be overridden with `-c`, so the caller skips the read instead of running it.
pub fn filters_off_args(root: &Path, cancel: &AtomicBool) -> Result<Vec<String>, String> {
    let mut drivers = Vec::new();
    for key in inspect_filter_config(filter_config_query(root, FILTER_CONFIG), cancel)? {
        let driver = filter_driver(&key).ok_or_else(|| {
            format!(
                "filter configuration Dial cannot disable is present ({key}); host-side Git read refused"
            )
        })?;
        if !drivers.contains(&driver) {
            drivers.push(driver);
        }
    }
    Ok(disabled_filter_args(&drivers))
}

const FILTER_CONFIG: &str = r"^filter\..*\.(clean|smudge|process)$";

const FILTER_OR_TEXTCONV_CONFIG: &str =
    r"^(filter\..*\.(clean|smudge|process)|diff\..*\.textconv)$";

fn filter_config_query(root: &Path, pattern: &str) -> Command {
    let mut query = Command::new("git");
    crate::tools::exec::sandbox::inherit_allowed_env(&mut query);
    query
        .args(hooks_off_args())
        .args(SAFE_GIT_ARGS)
        .args(["config", "--null", "--get-regexp", pattern])
        .current_dir(root)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    query
}

/// The effective, non-empty executable filter/textconv keys matching the query.
fn inspect_filter_config(query: Command, cancel: &AtomicBool) -> Result<Vec<String>, String> {
    let output = crate::runtime::process::run_with_policy(
        query,
        None,
        crate::runtime::process::Policy {
            may_mutate: false,
            fail_on_output_limit: true,
            ..crate::runtime::process::Policy::bounded(LOCAL_TIMEOUT, MAX_CAPTURE)
        },
        cancel,
        &mut |_, _| {},
    )?;
    if output.cancelled
        || output.timed_out
        || output.io_error.is_some()
        || output.output_incomplete
        || output.output_limited
    {
        return Err(output.failure("git configuration inspection", LOCAL_TIMEOUT));
    }
    if output.success() {
        // Git emits values in precedence order (including includes). An empty final
        // command disables a filter, so do not reject an explicitly disabled driver.
        let mut effective = std::collections::BTreeMap::new();
        for entry in output
            .stdout
            .split(|byte| *byte == 0)
            .filter(|entry| !entry.is_empty())
        {
            let split = entry
                .iter()
                .position(|byte| *byte == b'\n')
                .ok_or("Git returned malformed filter configuration; host-side read refused")?;
            effective.insert(&entry[..split], &entry[split + 1..]);
        }
        if effective.is_empty() {
            return Err(
                "Git returned incomplete filter configuration; host-side read refused".into(),
            );
        }
        return Ok(effective
            .iter()
            .filter(|(_, command)| !command.is_empty())
            .map(|(key, _)| String::from_utf8_lossy(key).into_owned())
            .collect());
    }
    if output.status.and_then(|status| status.code()) != Some(1) {
        return Err(
            "Git configuration could not be inspected safely; host-side read refused".into(),
        );
    }
    Ok(Vec::new())
}

/// Run `program` with a bounded time. Returns (success, stdout, stderr), each complete up to
/// `MAX_CAPTURE`; callers clip for display.
fn run_streams(inv: Invocation<'_>) -> Result<(bool, String, String), String> {
    run_streams_impl(inv, false)
}

fn run_streams_impl(
    inv: Invocation<'_>,
    require_complete: bool,
) -> Result<(bool, String, String), String> {
    let (out, err) = capture_streams(inv, require_complete, None)?;
    Ok((out.success(), out.stdout_text(), err))
}

fn capture_streams(
    inv: Invocation<'_>,
    require_complete: bool,
    stdin: Option<Vec<u8>>,
) -> Result<(crate::runtime::process::Finished, String), String> {
    let Invocation {
        program,
        args,
        root,
        timeout,
        hooks,
        envs,
        cancel,
        may_mutate,
    } = inv;
    let mut command = Command::new(program);
    let mut disabled_drivers = Vec::new();
    if program == "git" && (!may_mutate || hooks == Hooks::Guarded) {
        disabled_drivers = read_filter_drivers(root, cancel)?;
        crate::tools::exec::sandbox::inherit_allowed_env(&mut command);
    }
    if program == "git" {
        // Repository config is untrusted. Read-specific driver flags are added below.
        if hooks != Hooks::Repository {
            command.args(hooks_off_args());
        }
        if hooks == Hooks::Guarded {
            require_no_worktree_filters(&disabled_drivers)?;
            command.args(["-c", "submodule.recurse=false"]);
            command
                .env("GIT_ALLOW_PROTOCOL", "")
                .env("GIT_NO_LAZY_FETCH", "1");
        }
        command.args(SAFE_GIT_ARGS);
        if args.first().is_some_and(|arg| arg == "status") {
            command.arg("--literal-pathspecs");
        }
        command.args(disabled_filter_args(&disabled_drivers));
    } else if program == "jj" {
        command.args(["--no-pager", "--color=never"]);
    }
    if program == "git"
        && !may_mutate
        && args
            .first()
            .is_some_and(|arg| matches!(arg.as_str(), "diff" | "show" | "log" | "blame"))
    {
        // Git treats even an empty textconv value as an executable path. Disable
        // conversion before any caller-provided `--` path separator.
        command.arg(&args[0]).arg("--no-textconv");
        if args[0] != "blame" {
            command.arg("--no-ext-diff");
        }
        command.args(&args[1..]);
    } else {
        command.args(args);
    }
    command
        .current_dir(root)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GH_PROMPT_DISABLED", "1")
        .env("NO_COLOR", "1")
        .envs(envs.iter().copied())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut policy = crate::runtime::process::Policy::bounded(timeout, MAX_CAPTURE);
    policy.stderr_cap = MAX_CAPTURE;
    policy.may_mutate = may_mutate;
    policy.fail_on_output_limit = require_complete;
    let output =
        crate::runtime::process::run_with_policy(command, stdin, policy, cancel, &mut |_, _| {})?;
    if output.cancelled || output.timed_out || output.io_error.is_some() {
        return Err(output.failure(program, timeout));
    }
    if require_complete && (output.output_incomplete || output.output_limited) {
        return Err(output.failure(program, timeout));
    }
    if args.first().is_some_and(|arg| arg == "status")
        && (output.stdout_total > output.stdout.len()
            || output.stderr_total > output.stderr.len()
            || output.output_incomplete)
    {
        return Err("status output exceeded the capture limit or was incomplete; exact counts and full retention are unavailable. Retry with `path` to narrow the scope.".into());
    }
    let mut stderr = output.text(crate::runtime::process::Stream::Stderr);
    if !disabled_drivers.is_empty() {
        if !stderr.is_empty() && !stderr.ends_with('\n') {
            stderr.push('\n');
        }
        stderr.push_str(&disabled_filter_note(&disabled_drivers));
    }
    Ok((output, stderr))
}

/// Run `program` with a bounded time. Returns (success, stdout+stderr combined), complete up to
/// `MAX_CAPTURE`; callers clip for display.
fn run(inv: Invocation<'_>) -> Result<(bool, String), String> {
    let (ok, out, err) = run_streams(inv)?;
    Ok((ok, combine(out, err)))
}

fn strings(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|s| (*s).to_owned()).collect()
}

/// Run git with stdout and stderr returned separately. `mutating` calls honour repository hooks
/// unless `bypass_hooks`; reads never run hooks. `envs` lets callers use a scratch index.
fn git_streams(
    root: &Path,
    args: &[String],
    mutating: bool,
    bypass_hooks: bool,
    envs: &[(&str, &std::ffi::OsStr)],
    cancel: &AtomicBool,
) -> Result<(bool, String, String), String> {
    let hooks = if mutating && !bypass_hooks {
        Hooks::Repository
    } else {
        Hooks::Off
    };
    run_streams(Invocation {
        program: "git",
        args,
        root,
        timeout: LOCAL_TIMEOUT,
        hooks,
        envs,
        cancel,
        may_mutate: mutating,
    })
}

/// One entry of `git worktree list --porcelain`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Worktree {
    pub path: PathBuf,
    /// Short branch name with `refs/heads/` stripped; `None` when detached or bare.
    pub branch: Option<String>,
    pub head: String,
    pub bare: bool,
    pub detached: bool,
    pub locked: bool,
}

/// Parse `git worktree list --porcelain` into one entry per `worktree` block.
pub(crate) fn parse_worktrees(text: &str) -> Vec<Worktree> {
    let mut trees: Vec<Worktree> = Vec::new();
    for line in text.lines() {
        if let Some(path) = line.strip_prefix("worktree ") {
            trees.push(Worktree {
                path: PathBuf::from(path),
                branch: None,
                head: String::new(),
                bare: false,
                detached: false,
                locked: false,
            });
            continue;
        }
        let Some(tree) = trees.last_mut() else {
            continue;
        };
        if let Some(head) = line.strip_prefix("HEAD ") {
            tree.head = head.to_owned();
        } else if let Some(branch) = line.strip_prefix("branch refs/heads/") {
            tree.branch = Some(branch.to_owned());
        } else if line == "bare" {
            tree.bare = true;
        } else if line == "detached" {
            tree.detached = true;
        } else if line == "locked" || line.starts_with("locked ") {
            tree.locked = true;
        }
    }
    trees
}

/// Never-set cancel flag for helpers that run outside a tool call and cannot be interrupted.
static NEVER_CANCELLED: AtomicBool = AtomicBool::new(false);

/// Run git and return its stdout, or git's own message on failure. Stderr stays out of the success
/// value because callers parse stdout; a warning there would corrupt a diff or a file list.
fn git_checked(root: &Path, args: &[String], mutating: bool) -> Result<String, String> {
    match git_streams(root, args, mutating, false, &[], &NEVER_CANCELLED)? {
        (true, out, _) => Ok(out),
        (false, out, err) => Err(combine(out, err).trim().to_owned()),
    }
}

/// Worktrees registered for the repository containing `root`; the primary checkout is first.
pub fn worktree_list(root: &Path) -> Result<Vec<Worktree>, String> {
    let text = git_checked(root, &strings(&["worktree", "list", "--porcelain"]), false)?;
    Ok(parse_worktrees(&text))
}

/// Create `path` as a worktree on the new branch `branch`, based on `base`.
pub(crate) fn worktree_add(
    root: &Path,
    path: &Path,
    branch: &str,
    base: &str,
) -> Result<(), String> {
    let args = [
        "worktree".to_owned(),
        "add".to_owned(),
        "-b".to_owned(),
        branch.to_owned(),
        path.to_string_lossy().into_owned(),
        base.to_owned(),
    ];
    git_checked(root, &args, true).map(drop)
}

/// Create `path` on the new branch `branch` from `HEAD` and carry the source checkout's uncommitted
/// changes into it: tracked edits, staged or not, are applied as one binary
/// patch, and untracked files are copied (symlinks as links). Returns whether anything was carried over.
pub fn worktree_add_keep_changes(root: &Path, path: &Path, branch: &str) -> Result<bool, String> {
    worktree_add(root, path, branch, "HEAD")?;
    match carry_changes(root, path) {
        Ok(carried) => Ok(carried),
        Err(error) => {
            // Roll back the registered worktree and its new branch so a retry is not blocked.
            let _ = worktree_remove(root, path, true);
            let _ = run_checked(root, &["branch", "-D", branch], true);
            Err(error)
        }
    }
}

fn carry_changes(root: &Path, path: &Path) -> Result<bool, String> {
    let top = repo_toplevel(root)?;
    let patch = run_checked(
        &top,
        &[
            "diff",
            "HEAD",
            "--binary",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
        ],
        false,
    )?;
    let untracked = run_checked(
        &top,
        &["ls-files", "--others", "--exclude-standard", "-z"],
        false,
    )?;
    let untracked: Vec<&str> = untracked
        .split('\0')
        .filter(|name| !name.is_empty())
        .collect();
    if patch.is_empty() && untracked.is_empty() {
        return Ok(false);
    }
    if !patch.is_empty() {
        // A private, exclusively created file: the patch holds the whole uncommitted diff.
        let mut patch_file = tempfile::Builder::new()
            .prefix("dial-wt-")
            .suffix(".patch")
            .tempfile()
            .map_err(|e| e.to_string())?;
        std::io::Write::write_all(&mut patch_file, patch.as_bytes()).map_err(|e| e.to_string())?;
        run_checked(
            path,
            &["apply", "--binary", &patch_file.path().to_string_lossy()],
            true,
        )?;
    }
    for name in untracked {
        let (from, to) = (top.join(name), path.join(name));
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        copy_untracked(&from, &to).map_err(|e| format!("copying {name}: {e}"))?;
    }
    Ok(true)
}

/// Copies one untracked entry. A symlink stays a symlink: following it would copy content from
/// outside the repository, and a directory link cannot be copied as a file.
fn copy_untracked(from: &Path, to: &Path) -> std::io::Result<()> {
    let kind = std::fs::symlink_metadata(from)?.file_type();
    if kind.is_symlink() {
        #[cfg(unix)]
        return std::os::unix::fs::symlink(std::fs::read_link(from)?, to);
        #[cfg(windows)]
        {
            use std::os::windows::fs::{FileTypeExt, symlink_dir, symlink_file};
            let target = std::fs::read_link(from)?;
            // Use the recorded link kind even if the target does not exist. If Windows denies
            // link creation, propagate the error so the worktree is rolled back before cleanup.
            return if kind.is_symlink_dir() {
                symlink_dir(target, to)
            } else {
                symlink_file(target, to)
            };
        }
        #[cfg(not(any(unix, windows)))]
        return Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "cannot preserve a symbolic link on this platform",
        ));
    }
    std::fs::copy(from, to).map(drop)
}

/// Remove a registered worktree. A dirty or locked worktree is refused unless `force`.
pub fn worktree_remove(root: &Path, path: &Path, force: bool) -> Result<(), String> {
    let mut args = strings(&["worktree", "remove"]);
    if force {
        args.push("--force".to_owned());
    }
    args.push(path.to_string_lossy().into_owned());
    git_checked(root, &args, true).map(drop)
}

/// Default branch for interactive worktree creation. Git still checks for collisions.
pub fn default_worktree_branch() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format!("wt-{secs}")
}

/// Check HEAD and the checkout policy before allocating a sibling. The mutation
/// itself checks again, including configuration specific to the destination.
pub fn check_worktree_source(root: &Path) -> Result<(), String> {
    worktree_git(root, &["rev-parse", "--verify", "HEAD^{commit}"], false).map(drop)
}

/// Create a worktree from HEAD without copying or cleaning source edits or running hooks.
/// The caller supplies an exclusively allocated empty directory.
pub fn worktree_add_clean(root: &Path, path: &Path, branch: &str) -> Result<(), String> {
    worktree_add_guarded(root, path, branch, "HEAD")
}

fn worktree_add_guarded(root: &Path, path: &Path, branch: &str, base: &str) -> Result<(), String> {
    if branch.is_empty() || branch.starts_with('-') || !path.is_absolute() {
        return Err("invalid worktree branch or checkout path".into());
    }
    let text = path.to_str().ok_or("worktree path must be UTF-8")?;
    run_checked(
        root,
        &["check-ref-format", &format!("refs/heads/{branch}")],
        false,
    )?;
    worktree_mutation(
        root,
        &[
            "worktree",
            "add",
            "--no-checkout",
            "-b",
            branch,
            "--",
            text,
            base,
        ],
    )?;
    // The destination may activate additional config via includeIf or worktree config.
    // Inspect it before any checkout can run smudge filters. On failure, preserve the
    // explicit branch and report the partially created worktree instead of force-removing it.
    worktree_mutation(path, &["checkout", "--no-overwrite-ignore", branch, "--"]).map_err(|error| {
        format!("worktree registered at {text}, but checkout did not complete: {error}")
    })
}

/// Remove only an unchanged linked worktree. Preserve ignored files too, which Git's
/// non-force deletion does not promise to retain. Git remains the final dirty/lock gate.
pub fn worktree_remove_clean(root: &Path, path: &Path) -> Result<(), String> {
    // Git's removal gate also runs a status in the target itself.
    require_no_worktree_filters(&read_filter_drivers(path, &NEVER_CANCELLED)?)?;
    let status = run_checked(
        path,
        &[
            "status",
            "--porcelain=v1",
            "--untracked-files=all",
            "--ignored",
            "--ignore-submodules=none",
        ],
        false,
    )?;
    if !status.is_empty() {
        return Err(
            "worktree has tracked, untracked, or ignored files; nothing was removed".into(),
        );
    }
    let path = path.to_str().ok_or("worktree path must be UTF-8")?;
    worktree_mutation(root, &["worktree", "remove", "--", path])
}

fn require_no_worktree_filters(drivers: &[String]) -> Result<(), String> {
    if drivers.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "shared worktree mutation refused because Git conversion filters are configured ({})",
            drivers.join(", ")
        ))
    }
}

fn worktree_mutation(root: &Path, args: &[&str]) -> Result<(), String> {
    worktree_git(root, args, true).map(drop)
}

fn worktree_git(root: &Path, args: &[&str], may_mutate: bool) -> Result<Vec<u8>, String> {
    worktree_git_input(root, args, may_mutate, None)
}

fn worktree_git_input(
    root: &Path,
    args: &[&str],
    may_mutate: bool,
    stdin: Option<Vec<u8>>,
) -> Result<Vec<u8>, String> {
    guarded_checkout_git(root, args, may_mutate, stdin, &NEVER_CANCELLED)
}

/// Guard native checkout operations against hooks, conversion filters and submodule recursion.
pub(crate) fn guarded_checkout_git(
    root: &Path,
    args: &[&str],
    may_mutate: bool,
    stdin: Option<Vec<u8>>,
    cancel: &AtomicBool,
) -> Result<Vec<u8>, String> {
    let (out, err) = capture_streams(
        Invocation {
            program: "git",
            args: &strings(args),
            root,
            timeout: LOCAL_TIMEOUT,
            hooks: Hooks::Guarded,
            envs: &[],
            cancel,
            may_mutate,
        },
        true,
        stdin,
    )?;
    if out.success() {
        Ok(out.stdout)
    } else {
        Err(combine(out.stdout_text(), err).trim().to_owned())
    }
}

/// Run a git command and return stdout, or git's stderr on failure.
pub fn run_checked(root: &Path, args: &[&str], mutating: bool) -> Result<String, String> {
    git_checked(root, &strings(args), mutating)
}

/// Run a host-side Git read with a caller-owned deadline and optional private index environment.
/// Uses the same configuration, environment and 64 MiB capture guards as [`run_checked`].
///
/// # Errors
/// Returns an error for executable repository configuration, process failures or unsuccessful Git
/// commands. Arguments must describe a read, never a mutation or network operation.
pub fn run_read(
    root: &Path,
    args: &[&str],
    envs: &[(&str, &std::ffi::OsStr)],
    timeout: Duration,
) -> Result<String, String> {
    match run_streams(Invocation {
        program: "git",
        args: &strings(args),
        root,
        timeout,
        hooks: Hooks::Off,
        envs,
        cancel: &NEVER_CANCELLED,
        may_mutate: false,
    })? {
        (true, out, _) => Ok(out),
        (false, out, err) => Err(combine(out, err).trim().to_owned()),
    }
}

/// An independent baseline of the filtered development copy: no parent gitdir, remotes,
/// hooks, credential config, alternates or hardlinked objects are inherited.
pub fn initialize_private_snapshot(root: &Path) -> Result<(), String> {
    use std::ffi::OsStr;
    let gitdir = root.join(".git");
    let index = gitdir.join("index");
    let objects = gitdir.join("objects");
    let null = if cfg!(windows) { "NUL" } else { "/dev/null" };
    let env = [
        ("GIT_CONFIG_NOSYSTEM", OsStr::new("1")),
        ("GIT_CONFIG_GLOBAL", OsStr::new(null)),
        ("GIT_CONFIG_SYSTEM", OsStr::new(null)),
        ("GIT_CONFIG_COUNT", OsStr::new("0")),
        ("GIT_CONFIG_PARAMETERS", OsStr::new("")),
        ("GIT_DIR", gitdir.as_os_str()),
        ("GIT_COMMON_DIR", gitdir.as_os_str()),
        ("GIT_OBJECT_DIRECTORY", objects.as_os_str()),
        ("GIT_ALTERNATE_OBJECT_DIRECTORIES", OsStr::new("")),
        ("GIT_CONFIG", OsStr::new(null)),
        ("GIT_WORK_TREE", root.as_os_str()),
        ("GIT_INDEX_FILE", index.as_os_str()),
    ];
    // The snapshot holds exactly what the copy backends treat as the worker's source. Overlay
    // leaves build output visible (`target/` can be tens of gigabytes); `--force` adds ignored
    // files, so every dependency/build directory is excluded here by the same shared policy.
    let excludes: Vec<String> = crate::workspace_copy::DEPENDENCY_DIRS
        .iter()
        .flat_map(|name| {
            [
                format!(":(exclude){name}"),
                format!(":(glob,exclude)**/{name}/**"),
            ]
        })
        .chain(
            crate::workspace_copy::ROOT_GENERATED_DIRS
                .iter()
                .map(|name| format!(":(exclude){name}")),
        )
        .collect();
    let mut add = vec!["add", "--force", "--all", "--", "."];
    add.extend(excludes.iter().map(String::as_str));
    for args in [
        vec!["init", "--quiet", "--template="],
        add,
        vec![
            "-c",
            "user.name=Dial",
            "-c",
            "user.email=dial@localhost",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--quiet",
            "--allow-empty",
            "-m",
            "Isolated workspace baseline",
        ],
    ] {
        let (ok, out, err) =
            git_streams(root, &strings(&args), true, true, &env, &NEVER_CANCELLED)?;
        if !ok {
            return Err(combine(out, err));
        }
    }
    // Dependencies are available to checks but are never source changes in this repository.
    std::fs::create_dir_all(gitdir.join("info")).map_err(|error| error.to_string())?;
    std::fs::write(
        gitdir.join("info/exclude"),
        "node_modules/\n.venv/\nvenv/\nvendor/\n",
    )
    .map_err(|error| error.to_string())?;
    Ok(())
}

/// The repository's top-level directory. Patch paths and untracked paths are relative to it, so
/// `/wt` must run its diff and clean from there, not from a launch subdirectory.
pub fn repo_toplevel(root: &Path) -> Result<PathBuf, String> {
    run_checked(root, &["rev-parse", "--show-toplevel"], false)
        .map(|top| PathBuf::from(top.trim_end_matches(['\n', '\r'])))
}

/// Reset tracked files to HEAD and remove untracked, non-ignored files from the source checkout once
/// `/wt` has moved its changes into a worktree.
pub fn clean_source_checkout(root: &Path) -> Result<(), String> {
    let top = repo_toplevel(root)?;
    run_checked(&top, &["reset", "--hard", "HEAD"], true)?;
    run_checked(&top, &["clean", "-fd"], true)?;
    Ok(())
}

/// True when the workspace is a jj repository (possibly colocated with git).
pub(crate) fn is_jj(root: &Path) -> bool {
    root.join(".jj").is_dir()
}

fn use_jj(root: &Path, args: &Value, action: &str) -> Result<bool, String> {
    let jj_action = matches!(action, "status" | "diff" | "log" | "commit");
    match opt_str(args, "vcs")? {
        Some("git") => Ok(false),
        Some("jj") if jj_action => Ok(true),
        Some("jj") => Err(format!(
            "{action} has no jj form here; use vcs \"git\" or bash"
        )),
        Some(other) => Err(format!("unknown vcs {other:?}; use \"git\" or \"jj\"")),
        None => Ok(jj_action && is_jj(root)),
    }
}

fn jj_dispatch(
    ws: &Workspace,
    root: &Path,
    args: &Value,
    action: &str,
    cancel: &AtomicBool,
) -> Result<(bool, String), String> {
    let jj = |a: Vec<String>| {
        run(Invocation {
            program: "jj",
            args: &a,
            root,
            timeout: LOCAL_TIMEOUT,
            hooks: Hooks::Off,
            envs: &[],
            cancel,
            may_mutate: !READS.contains(&action),
        })
    };
    match action {
        "status" => {
            let mut a = strings(&["status"]);
            a.extend(
                status_paths(ws, root, args)?
                    .iter()
                    .map(|path| jj_file(path)),
            );
            jj(a)
        }
        "diff" => {
            if opt_bool(args, "staged")? {
                return Err("jj has no staging area; diff shows the working-copy change (omit `staged`, or pass vcs \"git\")".into());
            }
            let mut a = if opt_bool(args, "stat")? {
                strings(&["diff", "--stat"])
            } else if opt_bool(args, "name_only")? {
                strings(&["diff", "--name-only"])
            } else {
                strings(&["diff", "--git"])
            };
            if let Some(base) = opt_str(args, "base")? {
                a.extend(["--from".into(), valid_ref(base)?.to_owned()]);
            }
            if let Some(head) = opt_str(args, "head")? {
                a.extend(["--to".into(), valid_ref(head)?.to_owned()]);
            }
            let scopes = optional_paths(ws, root, args)?;
            a.extend(scopes.iter().map(|path| jj_file(path)));
            jj(a)
        }
        "log" => {
            for field in ["grep", "author"] {
                if opt_str(args, field)?.is_some() {
                    return Err(format!(
                        "jj log does not accept `{field}` here; omit it, or pass vcs \"git\""
                    ));
                }
            }
            let n = opt_u64(args, "limit")?.unwrap_or(20).clamp(1, 50);
            let mut a = vec!["log".into(), "--limit".into(), n.to_string()];
            if opt_bool(args, "stat")? {
                a.push("--stat".into());
            }
            if let Some(rev) = opt_str(args, "rev")? {
                a.extend(["-r".into(), valid_rev_range(rev)?.to_owned()]);
            }
            let scopes = optional_paths(ws, root, args)?;
            a.extend(scopes.iter().map(|path| jj_file(path)));
            jj(a)
        }
        "commit" => {
            let message = commit_message(args)?;
            let mut a = strings(&["commit", "-m", message]);
            if args.get("paths").is_some_and(|p| !p.is_null()) {
                a.extend(paths(ws, root, args)?.into_iter().map(|p| jj_file(&p)));
            }
            jj(a)
        }
        _ => unreachable!("use_jj limits actions"),
    }
}

/// A path as a literal jj fileset, never a revset or option.
///
/// `file:"<path>"` with the path as a jj string literal. jj's literal grammar accepts raw UTF-8
/// plus the escapes `\" \\ \t \r \n \0 \e \xHH`; Rust's `{:?}` would emit `\u{..}`, which jj rejects.
fn jj_file(path: &str) -> String {
    let mut out = String::from("file:\"");
    for c in path.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            '\n' => out.push_str("\\n"),
            '\0' => out.push_str("\\0"),
            '\x1b' => out.push_str("\\e"),
            c if c.is_ascii_control() => out.push_str(&format!("\\x{:02x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn commit_message(args: &Value) -> Result<&str, String> {
    let message = req_str(args, "message")?.trim();
    if message.is_empty() || message.len() > MAX_MESSAGE {
        return Err(format!("commit message must be 1..{MAX_MESSAGE} bytes"));
    }
    Ok(message)
}

/// Both porcelain views have an ordinary change. Unmerged pairs have no single staged version;
/// untracked paths (including recreated staged deletions) are reported separately by Git.
fn split_version_note(status: &str, staged_diff: Option<bool>) -> Option<String> {
    const SAMPLE: usize = 5;
    const PATH_CHARS: usize = 160;
    let mut count = 0;
    let mut paths = String::new();
    for line in status.lines() {
        let [index, worktree, b' ', ..] = line.as_bytes() else {
            continue;
        };
        if !b"MTARC".contains(index) || !b"MTD".contains(worktree) {
            continue;
        }
        count += 1;
        if count <= SAMPLE {
            paths.push_str("\n  ");
            paths.extend(line.chars().take(PATH_CHARS));
            if line.chars().nth(PATH_CHARS).is_some() {
                paths.push('…');
            }
        }
    }
    if count == 0 {
        return None;
    }
    let view = match staged_diff {
        None => {
            "`diff` compares index → worktree; `diff` with `staged: true` compares HEAD → index."
        }
        Some(false) => {
            "This diff compares index → worktree; the staged changes (HEAD → index) are separate."
        }
        Some(true) => {
            "This diff compares HEAD → index; the unstaged changes (index → worktree) are separate."
        }
    };
    let mut note =
        format!("Staged and unstaged changes on {count} path(s) (XY = index/worktree):{paths}");
    if count > SAMPLE {
        note.push_str(&format!("\n  … {} more", count - SAMPLE));
    }
    note.push('\n');
    note.push_str(view);
    Some(note)
}

fn git_status_streams(
    root: &Path,
    paths: &[String],
    primary: bool,
    cancel: &AtomicBool,
) -> Result<(bool, String, String), String> {
    let mut args = strings(&["status", "--porcelain=v1"]);
    if primary {
        args.extend(strings(&["--branch", "--untracked-files=all"]));
    } else {
        // Auxiliary context does not need to enumerate untracked files or inspect dirty
        // submodule worktrees. A changed gitlink still appears with this setting.
        args.extend(strings(&[
            "--untracked-files=no",
            "--ignore-submodules=dirty",
        ]));
    }
    if !paths.is_empty() {
        args.push("--".into());
        args.extend_from_slice(paths);
    }
    run_streams(Invocation {
        program: "git",
        args: &args,
        root,
        timeout: if primary {
            LOCAL_TIMEOUT
        } else {
            Duration::from_secs(2)
        },
        hooks: Hooks::Off,
        envs: &[],
        cancel,
        may_mutate: false,
    })
}

/// Keep the exact porcelain output retrievable, but do not flood context with a file inventory.
fn status_output(ws: &Workspace, text: &str) -> String {
    const SAMPLE_PATHS: usize = 20;
    const SAMPLE_CHARS: usize = 240;
    let is_entry = |line: &str| {
        let bytes = line.as_bytes();
        bytes.get(2) == Some(&b' ') && bytes[..2].iter().all(|code| b" MTADRCU?!".contains(code))
    };
    let entries: Vec<_> = text.lines().filter(|line| is_entry(line)).collect();
    if entries.len() <= SAMPLE_PATHS && text.len() <= 4096 {
        return text.to_owned();
    }
    let uri = match ws
        .artifacts()
        .map(|store| store.retain_with_integrity(text))
    {
        Some(Ok((uri, integrity)))
            if matches!(
                integrity.retention,
                crate::runtime::execution::Completeness::Complete
            ) =>
        {
            uri
        }
        Some(Ok(_)) => {
            return format!(
                "{text}\n[status summary bypassed: artifact retention was incomplete; complete status returned inline]"
            );
        }
        Some(Err(error)) => {
            return format!(
                "{text}\n[status summary bypassed: complete status could not be retained: {error:#}; complete status returned inline]"
            );
        }
        None => {
            return format!(
                "{text}\n[status summary bypassed: no artifact store; complete status returned inline]"
            );
        }
    };
    let mut counts = std::collections::BTreeMap::<&str, usize>::new();
    for line in &entries {
        if let Some(code) = line.get(..2) {
            *counts.entry(code).or_default() += 1;
        }
    }
    let mut out = String::new();
    for header in text.lines().filter(|line| line.starts_with("## ")) {
        out.extend(header.chars().take(SAMPLE_CHARS));
        out.push('\n');
    }
    out.push_str(&format!(
        "Status: {} entries (paths; renames count once).\nXY status counts (index/worktree; ??=untracked):",
        entries.len()
    ));
    for (code, count) in counts {
        out.push_str(&format!(" {code:?}={count}"));
    }
    out.push_str(&format!(
        "\nSample paths (first {}):\n",
        entries.len().min(SAMPLE_PATHS)
    ));
    for line in entries.iter().take(SAMPLE_PATHS) {
        out.extend(line.chars().take(SAMPLE_CHARS));
        if line.chars().count() > SAMPLE_CHARS {
            out.push_str("… [path shortened]");
        }
        out.push('\n');
    }
    if text
        .lines()
        .any(|line| !line.starts_with("## ") && !is_entry(line))
    {
        out.push_str("Additional diagnostics are included in complete output.\n");
    }
    out.push_str(&format!(
        "Complete status ({} bytes): {uri}; retrieve with read.",
        text.len()
    ));
    out.push_str("\nSample only; use git status with `path` to inspect a scope.");
    out
}

fn dispatch(
    ws: &Workspace,
    args: &Value,
    bypass_hooks: bool,
    cancel: &AtomicBool,
) -> Result<ToolOutput, String> {
    let action = req_str(args, "action")?;
    let root_buf = repo_root(ws, args)?;
    let root = root_buf.as_path();
    let git = |a: Vec<String>, t: Duration| {
        run(Invocation {
            program: "git",
            args: &a,
            root,
            timeout: t,
            hooks: Hooks::Off,
            envs: &[],
            cancel,
            may_mutate: !READS.contains(&action),
        })
    };
    // Approved repository changes honour hooks/signing unless the operator bypasses them.
    let hooked = if bypass_hooks {
        Hooks::Off
    } else {
        Hooks::Repository
    };
    let git_hooked = |a: Vec<String>, t: Duration| {
        run(Invocation {
            program: "git",
            args: &a,
            root,
            timeout: t,
            hooks: hooked,
            envs: &[],
            cancel,
            may_mutate: !READS.contains(&action),
        })
    };
    let gh = |a: Vec<String>| {
        run(Invocation {
            program: "gh",
            args: &a,
            root,
            timeout: NETWORK_TIMEOUT,
            hooks: Hooks::Off,
            envs: &[],
            cancel,
            may_mutate: !READS.contains(&action),
        })
    };
    let mut note: Option<String> = None;
    let jj = use_jj(root, args, action)?;
    let (ok, text) = if jj {
        jj_dispatch(ws, root, args, action, cancel)?
    } else {
        match action {
            "status" => {
                let scopes = status_paths(ws, root, args)?;
                let (ok, stdout, stderr) = git_status_streams(root, &scopes, true, cancel)?;
                if ok {
                    note = split_version_note(&stdout, None);
                }
                (ok, combine(stdout, stderr))
            }
            "diff" => {
                let staged = opt_bool(args, "staged")?;
                let base = opt_str(args, "base")?;
                let head = opt_str(args, "head")?;
                if head.is_some() && (staged || base.is_none()) {
                    return Err(
                        "diff `head` requires `base` and cannot combine with `staged`".into(),
                    );
                }
                let mut a = strings(&["diff", "--no-color", "--no-ext-diff", "--no-textconv"]);
                if staged {
                    a.push("--staged".into());
                }
                if opt_bool(args, "stat")? {
                    a.push("--stat".into());
                }
                if opt_bool(args, "name_only")? {
                    a.push("--name-only".into());
                }
                match (base, head) {
                    (Some(b), Some(h)) => {
                        a.push(format!("{}..{}", valid_ref(b)?, valid_ref(h)?));
                    }
                    (Some(b), None) => a.push(valid_ref(b)?.to_owned()),
                    (None, _) => {}
                }
                let filter_paths = optional_paths(ws, root, args)?;
                if !filter_paths.is_empty() {
                    a.push("--".into());
                    a.extend_from_slice(&filter_paths);
                }
                let (ok, text) = git(a, LOCAL_TIMEOUT)?;
                // `base`/`head` can compare other versions, not these two local deltas.
                // Preserve the requested diff even when optional context cannot be captured.
                // The probe uses literal paths; it cannot expand the caller's declared scope.
                if ok
                    && base.is_none()
                    && !text.trim().is_empty()
                    && let Ok((true, status, _)) =
                        git_status_streams(root, &filter_paths, false, cancel)
                {
                    note = split_version_note(&status, Some(staged));
                }
                (ok, text)
            }
            "log" => {
                let n = opt_u64(args, "limit")?.unwrap_or(20).clamp(1, 50);
                let mut a = vec![
                    "log".into(),
                    "--no-color".into(),
                    "--decorate".into(),
                    "--date=short".into(),
                    format!("-n{n}"),
                    "--format=%h %ad %an  %s%d".into(),
                ];
                if opt_bool(args, "stat")? {
                    a.push("--stat".into());
                }
                if let Some(grep) = opt_str(args, "grep")? {
                    a.push("--fixed-strings".into());
                    a.push(format!("--grep={}", valid_query(grep, "grep")?));
                }
                if let Some(author) = opt_str(args, "author")? {
                    a.push(format!("--author={}", valid_query(author, "author")?));
                }
                if let Some(rev) = opt_str(args, "rev")? {
                    a.push(valid_rev_range(rev)?.to_owned());
                }
                let filter_paths = optional_paths(ws, root, args)?;
                if !filter_paths.is_empty() {
                    a.push("--".into());
                    a.extend(filter_paths);
                }
                git(a, LOCAL_TIMEOUT)?
            }
            "reflog" => {
                let n = opt_u64(args, "limit")?.unwrap_or(20).clamp(1, 50);
                git(
                    vec![
                        "reflog".into(),
                        "show".into(),
                        "--no-color".into(),
                        format!("-n{n}"),
                        "--format=%h %gd %gs".into(),
                        "HEAD".into(),
                    ],
                    LOCAL_TIMEOUT,
                )?
            }
            "show" => {
                let (target, is_blob) = valid_show_target(req_str(args, "rev")?)?;
                let mut a = vec![
                    "show".into(),
                    "--no-color".into(),
                    "--no-ext-diff".into(),
                    "--no-textconv".into(),
                ];
                if !is_blob {
                    a.push("--stat".into());
                    a.push("--patch".into());
                }
                a.push(target.into());
                git(a, LOCAL_TIMEOUT)?
            }
            "blame" => {
                let mut a = strings(&["blame", "-w", "--date=short"]);
                let start = opt_u64(args, "start")?;
                let end = opt_u64(args, "end")?;
                match (start, end) {
                    (Some(s), Some(e)) if s >= 1 && e >= s => a.push(format!("-L{s},{e}")),
                    (Some(s), None) if s >= 1 => a.push(format!("-L{s},+40")),
                    (None, Some(e)) if e >= 1 => a.push(format!("-L1,{e}")),
                    (None, None) => {}
                    _ => return Err("blame needs 1 ≤ start ≤ end".into()),
                }
                if let Some(rev) = opt_str(args, "rev")? {
                    a.push(valid_ref(rev)?.to_owned());
                }
                a.push("--".into());
                a.push(one_path(ws, root, req_str(args, "path")?)?);
                git(a, LOCAL_TIMEOUT)?
            }
            "branches" => git(
                strings(&["branch", "--all", "--verbose", "--no-color"]),
                LOCAL_TIMEOUT,
            )?,
            "stash_list" => {
                let n = opt_u64(args, "limit")?.unwrap_or(20).clamp(1, 50);
                git(
                    vec![
                        "stash".into(),
                        "list".into(),
                        "--no-color".into(),
                        format!("-n{n}"),
                        "--format=%gd %gs".into(),
                    ],
                    LOCAL_TIMEOUT,
                )?
            }
            "stash_show" => {
                let rev = match opt_str(args, "rev")? {
                    Some(r) => valid_ref(r)?,
                    None => "stash@{0}",
                };
                let mut a = strings(&[
                    "stash",
                    "show",
                    "--no-color",
                    "--no-ext-diff",
                    "--no-textconv",
                ]);
                if opt_bool(args, "name_only")? {
                    a.push("--name-only".into());
                } else if opt_bool(args, "stat")? {
                    a.push("--stat".into());
                } else {
                    a.extend(strings(&["--stat", "--patch"]));
                }
                a.push(rev.into());
                git(a, LOCAL_TIMEOUT)?
            }
            "tags" => {
                let n = opt_u64(args, "limit")?.unwrap_or(20).clamp(1, 50) as usize;
                let (ok, raw) = git(
                    strings(&["tag", "--list", "--sort=-creatordate"]),
                    LOCAL_TIMEOUT,
                )?;
                if ok {
                    let lines: Vec<&str> = raw.lines().take(n).collect();
                    (true, lines.join("\n"))
                } else {
                    (false, raw)
                }
            }
            "remotes" => git(strings(&["remote", "-v"]), LOCAL_TIMEOUT)?,
            "rev_parse" => match (opt_str(args, "base")?, opt_str(args, "head")?) {
                (Some(b), Some(h)) => git(
                    vec![
                        "merge-base".into(),
                        valid_ref(b)?.to_owned(),
                        valid_ref(h)?.to_owned(),
                    ],
                    LOCAL_TIMEOUT,
                )?,
                (Some(_), None) | (None, Some(_)) => {
                    return Err("rev_parse merge-base needs both `base` and `head`".into());
                }
                (None, None) => {
                    let mut a = strings(&["rev-parse"]);
                    if let Some(rev) = opt_str(args, "rev")? {
                        a.push("--verify".into());
                        a.push(valid_ref(rev)?.to_owned());
                    } else {
                        a.extend(strings(&["--abbrev-ref", "HEAD", "HEAD"]));
                    }
                    git(a, LOCAL_TIMEOUT)?
                }
            },
            "add" => {
                let mut a = strings(&["add", "--"]);
                a.extend(paths(ws, root, args)?);
                git(a, LOCAL_TIMEOUT)?
            }
            "unstage" => {
                let mut a = strings(&["restore", "--staged", "--"]);
                a.extend(paths(ws, root, args)?);
                git(a, LOCAL_TIMEOUT)?
            }
            "commit" => {
                let message = commit_message(args)?;
                // Ignoring a scope here would commit staged work the caller meant to leave out.
                if ["path", "paths"]
                    .iter()
                    .any(|field| args.get(*field).is_some_and(|v| !v.is_null()))
                {
                    return Err("git commit takes everything staged and does not accept `path` or `paths`; stage the files with add, and unstage anything else first".into());
                }
                let mut a = strings(&["commit"]);
                if bypass_hooks {
                    a.extend(strings(&["--no-verify", "--no-gpg-sign"]));
                    note = Some(HOOKS_SKIPPED.to_owned());
                }
                if opt_bool(args, "all")? {
                    a.push("--all".into());
                }
                a.extend(["-m".into(), message.to_owned()]);
                git_hooked(a, LOCAL_TIMEOUT)?
            }
            "branch_create" => {
                let name = valid_ref(req_str(args, "name")?)?;
                let mut a = strings(&["switch", "-c", name]);
                if let Some(from) = opt_str(args, "from")? {
                    a.push(valid_ref(from)?.to_owned());
                }
                git_hooked(a, LOCAL_TIMEOUT)?
            }
            "switch" => git_hooked(
                vec!["switch".into(), valid_ref(req_str(args, "name")?)?.into()],
                LOCAL_TIMEOUT,
            )?,
            "push" => {
                let mut a = strings(&["push"]);
                if bypass_hooks {
                    a.push("--no-verify".into());
                    note = Some(HOOKS_SKIPPED.to_owned());
                }
                if let Some(remote) = opt_str(args, "remote")? {
                    a.push(valid_ref(remote)?.to_owned());
                } else {
                    a.push("origin".into());
                }
                match opt_str(args, "branch")? {
                    Some(branch) => a.push(valid_ref(branch)?.to_owned()),
                    None => a.push("HEAD".into()),
                }
                git_hooked(a, NETWORK_TIMEOUT)?
            }
            "pr_view" => gh(strings(&["pr", "view", &number(args)?]))?,
            "pr_checks" => gh(strings(&["pr", "checks", &number(args)?]))?,
            "issue_view" => gh(strings(&["issue", "view", &number(args)?, "--comments"]))?,
            "pr_create" => {
                let title = req_str(args, "title")?.trim();
                let body = req_str(args, "body")?;
                if title.is_empty() || title.len() > 256 || body.len() > 64 * 1024 {
                    return Err("pr_create needs a title (≤256 bytes) and a body (≤64 KiB)".into());
                }
                let mut a = strings(&["pr", "create", "--title", title, "--body", body]);
                if let Some(base) = opt_str(args, "base")? {
                    a.extend(["--base".into(), valid_ref(base)?.to_owned()]);
                }
                if opt_bool(args, "draft")? {
                    a.push("--draft".into());
                }
                gh(a)?
            }
            other => return Err(format!("unknown git action {other:?}")),
        }
    };
    let mut text = if ok && action == "status" && !jj {
        status_output(ws, text.trim_end())
    } else {
        clip_with_hint(
            ws,
            text.trim_end().to_owned(),
            "narrow the request with `path`, `limit` or a smaller range",
        )
    };
    if text.is_empty() {
        text = "(no output)".to_owned();
    }
    if let Some(note) = note {
        text.push('\n');
        text.push_str(&note);
    }
    Ok(if ok {
        ToolOutput::ok(text)
    } else {
        ToolOutput::err(text)
    })
}

impl Tool for Git {
    fn concurrency(&self, args: &Value) -> crate::tools::integrations::ext::Concurrency {
        if self.needs_approval(args) {
            crate::tools::integrations::ext::Concurrency::Exclusive
        } else {
            crate::tools::integrations::ext::Concurrency::Shared
        }
    }

    /// Object-database and GitHub reads touch no working-tree file; working-tree reads declare
    /// their `path`, or every root without one. jj snapshots the whole working copy first.
    fn resources(
        &self,
        workspace: &Workspace,
        args: &Value,
    ) -> Option<crate::tools::surface::resources::Access> {
        use crate::tools::surface::resources::{Access, workspace_reads};
        let action = args["action"].as_str().filter(|a| READS.contains(a))?;
        let root = repo_root(workspace, args).ok()?;
        if use_jj(&root, args, action).ok()? {
            return Some(workspace_reads(workspace));
        }
        match (action, args["path"].as_str()) {
            (
                "log" | "reflog" | "show" | "branches" | "stash_list" | "stash_show" | "tags"
                | "remotes" | "rev_parse" | "pr_view" | "pr_checks" | "issue_view",
                _,
            ) => Some(Access::default()),
            ("status" | "diff" | "blame", Some(path)) => {
                let rel = one_path(workspace, &root, path).ok()?;
                let abs = root.join(rel);
                let ws_rel = abs
                    .strip_prefix(workspace.root())
                    .unwrap_or(&abs)
                    .to_path_buf();
                Some(Access {
                    reads: vec![ws_rel],
                    writes: Vec::new(),
                })
            }
            ("status" | "diff", None) => Some(workspace_reads(workspace)),
            _ => None,
        }
    }

    fn name(&self) -> &str {
        "git"
    }

    fn schema(&self) -> Value {
        tool_schema(
            "git",
            DESCRIPTION,
            json!({
                "action": {"type": "string", "enum": ["status", "diff", "log", "reflog", "show", "blame", "branches", "stash_list", "stash_show", "tags", "remotes", "rev_parse", "add", "unstage", "commit", "branch_create", "switch", "push", "pr_create", "pr_view", "pr_checks", "issue_view"]},
                "cwd": {"type": "string", "description": "Sub-repo directory relative to workspace root"},
                "repo": {"type": "string", "description": "Alias for cwd"},
                "vcs": {"type": "string", "enum": ["git", "jj"], "description": "status/diff/log/commit: force git or jj"},
                "start": {"type": "integer", "minimum": 1, "description": "blame: first line"},
                "end": {"type": "integer", "minimum": 1, "description": "blame: last line"},
                "paths": {"type": "array", "items": {"type": "string"}, "description": "status/diff/log: scope list instead of path; add/unstage: workspace paths; jj commit: scope"},
                "path": {"type": "string", "description": "status/diff/log: path filter; blame: file"},
                "staged": {"type": "boolean", "description": "diff: staged changes"},
                "stat": {"type": "boolean", "description": "diff/log/stash_show: diffstat summary"},
                "name_only": {"type": "boolean", "description": "diff/stash_show: changed file names only"},
                "base": {"type": "string", "description": "diff: base ref; rev_parse: merge-base A; pr_create: base branch"},
                "head": {"type": "string", "description": "diff: compare base..head; rev_parse: merge-base B"},
                "rev": {"type": "string", "description": "show/blame/stash_show/rev_parse: ref; log: ref or a..b"},
                "grep": {"type": "string", "description": "log: commit message text filter (git only)"},
                "author": {"type": "string", "description": "log: author filter (git only)"},
                "limit": {"type": "integer", "minimum": 1, "maximum": 50, "description": "log/reflog/stash_list/tags: max entries (default 20)"},
                "message": {"type": "string", "description": "commit: message"},
                "all": {"type": "boolean", "description": "commit: include tracked changes"},
                "name": {"type": "string", "description": "branch_create/switch: branch name"},
                "from": {"type": "string", "description": "branch_create: starting ref (default HEAD)"},
                "remote": {"type": "string", "description": "push: remote (default origin)"},
                "branch": {"type": "string", "description": "push: branch (default HEAD)"},
                "title": {"type": "string", "description": "pr_create: title"},
                "body": {"type": "string", "description": "pr_create: description (required)"},
                "draft": {"type": "boolean", "description": "pr_create: open as draft"},
                "number": {"type": "integer", "minimum": 1, "description": "pr_view/pr_checks/issue_view: number"}
            }),
            &["action"],
        )
    }

    fn needs_approval(&self, args: &Value) -> bool {
        !args["action"].as_str().is_some_and(|a| READS.contains(&a))
    }

    fn call(&self, ctx: &ToolContext, args: &Value) -> ToolOutput {
        dispatch(ctx.workspace, args, self.bypass_hooks, &NEVER_CANCELLED).unwrap_or_else(|e| {
            ToolOutput::err(crate::tools::surface::action_contract::append_contract(
                "git",
                &self.schema(),
                args,
                GIT_CONTRACTS,
                e,
            ))
        })
    }

    fn call_streaming(
        &self,
        ctx: &ToolContext,
        args: &Value,
        _on_event: &(dyn Fn(ToolEvent) + Sync),
        cancel: &AtomicBool,
    ) -> ToolOutput {
        dispatch(ctx.workspace, args, self.bypass_hooks, cancel).unwrap_or_else(|e| {
            ToolOutput::err(crate::tools::surface::action_contract::append_contract(
                "git",
                &self.schema(),
                args,
                GIT_CONTRACTS,
                e,
            ))
        })
    }
}

const GIT_CONTRACTS: &[crate::tools::surface::action_contract::ActionContract] = &[
    crate::tools::surface::action_contract::ActionContract {
        action: "status",
        required: &[],
        optional: &["path", "paths", "vcs", "cwd"],
        note: "Use path or paths, not both.",
    },
    crate::tools::surface::action_contract::ActionContract {
        action: "diff",
        required: &[],
        optional: &[
            "staged",
            "stat",
            "name_only",
            "base",
            "head",
            "path",
            "paths",
            "vcs",
            "cwd",
        ],
        note: "path or paths, not both; head requires base and excludes staged",
    },
    crate::tools::surface::action_contract::ActionContract {
        action: "log",
        required: &[],
        optional: &[
            "limit", "stat", "grep", "author", "rev", "path", "paths", "vcs", "cwd",
        ],
        note: "path or paths, not both; grep and author are git only",
    },
    crate::tools::surface::action_contract::ActionContract {
        action: "reflog",
        required: &[],
        optional: &["limit", "cwd"],
        note: "",
    },
    crate::tools::surface::action_contract::ActionContract {
        action: "show",
        required: &["rev"],
        optional: &["cwd"],
        note: "rev may be a ref or <ref>:<path>",
    },
    crate::tools::surface::action_contract::ActionContract {
        action: "blame",
        required: &["path"],
        optional: &["rev", "start", "end", "cwd"],
        note: "",
    },
    crate::tools::surface::action_contract::ActionContract {
        action: "branches",
        required: &[],
        optional: &["cwd"],
        note: "",
    },
    crate::tools::surface::action_contract::ActionContract {
        action: "stash_list",
        required: &[],
        optional: &["limit", "cwd"],
        note: "",
    },
    crate::tools::surface::action_contract::ActionContract {
        action: "stash_show",
        required: &[],
        optional: &["rev", "stat", "name_only", "cwd"],
        note: "",
    },
    crate::tools::surface::action_contract::ActionContract {
        action: "tags",
        required: &[],
        optional: &["limit", "cwd"],
        note: "",
    },
    crate::tools::surface::action_contract::ActionContract {
        action: "remotes",
        required: &[],
        optional: &["cwd"],
        note: "",
    },
    crate::tools::surface::action_contract::ActionContract {
        action: "rev_parse",
        required: &[],
        optional: &["rev", "base", "head", "cwd"],
        note: "",
    },
    crate::tools::surface::action_contract::ActionContract {
        action: "add",
        required: &["paths"],
        optional: &["path", "cwd"],
        note: "paths array or single path",
    },
    crate::tools::surface::action_contract::ActionContract {
        action: "unstage",
        required: &["paths"],
        optional: &["path", "cwd"],
        note: "paths array or single path",
    },
    crate::tools::surface::action_contract::ActionContract {
        action: "commit",
        required: &["message"],
        optional: &["all", "paths", "vcs", "cwd"],
        note: "paths is jj only; git commits what is staged",
    },
    crate::tools::surface::action_contract::ActionContract {
        action: "branch_create",
        required: &["name"],
        optional: &["from", "cwd"],
        note: "",
    },
    crate::tools::surface::action_contract::ActionContract {
        action: "switch",
        required: &["name"],
        optional: &["cwd"],
        note: "",
    },
    crate::tools::surface::action_contract::ActionContract {
        action: "push",
        required: &[],
        optional: &["remote", "branch", "cwd"],
        note: "",
    },
    crate::tools::surface::action_contract::ActionContract {
        action: "pr_create",
        required: &["title", "body"],
        optional: &["base", "draft", "cwd"],
        note: "",
    },
    crate::tools::surface::action_contract::ActionContract {
        action: "pr_view",
        required: &["number"],
        optional: &["cwd"],
        note: "",
    },
    crate::tools::surface::action_contract::ActionContract {
        action: "pr_checks",
        required: &["number"],
        optional: &["cwd"],
        note: "",
    },
    crate::tools::surface::action_contract::ActionContract {
        action: "issue_view",
        required: &["number"],
        optional: &["cwd"],
        note: "",
    },
];

#[cfg(test)]
mod tests;
