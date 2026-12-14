//! Fixed Git panel actions on the active workspace. The RPC actor collects one-shot review;
//! only the Git owner's restricted mutation primitives may touch the index or a ref.
use super::{check_keys, coded};
use crate::agent::{Agent, Decision, Ui};
use crate::commit::{
    GenerationConfig, GenerationInput, format_conventional_commit, generate, resolve_commit_config,
};
use crate::config::types::{Approval, SandboxMode};
use crate::git_panel::Repo;
use crate::tools::vcs::git::reviewed as git;
use anyhow::Result;
use dial_protocol::ErrorCode;
use serde_json::{Value, json};
use std::{
    path::{Component, Path},
    sync::atomic::{AtomicBool, Ordering},
};

const TEXT_LIMIT: usize = 48 * 1024;
const INDEX_LIMIT: usize = 256 * 1024;
const MESSAGE_LIMIT: usize = 8 * 1024;
const DIFF: &[&str] = &[
    "--binary",
    "--full-index",
    "--no-color",
    "--no-ext-diff",
    "--no-textconv",
    "--no-renames",
    "--no-relative",
    "--src-prefix=a/",
    "--dst-prefix=b/",
    "--ignore-submodules=dirty",
    "--submodule=short",
];

fn invalid(error: impl std::fmt::Display) -> anyhow::Error {
    coded(ErrorCode::InvalidParams, error)
}
fn refused(error: impl std::fmt::Display) -> anyhow::Error {
    coded(ErrorCode::Refused, error)
}
fn failed(error: impl std::fmt::Display) -> anyhow::Error {
    coded(ErrorCode::Failed, error)
}

fn value<'a>(params: &'a Value, field: &str, limit: usize) -> Result<Option<&'a str>> {
    params
        .get(field)
        .map(|field_value| {
            field_value
                .as_str()
                .filter(|text| {
                    !text.trim().is_empty() && !text.contains('\0') && text.len() <= limit
                })
                .ok_or_else(|| {
                    invalid(format!(
                        "git_panel requires a nonempty {field} string of at most {limit} bytes"
                    ))
                })
        })
        .transpose()
}

fn boolean(params: &Value, field: &str) -> Result<bool> {
    params
        .get(field)
        .map(|flag| {
            flag.as_bool()
                .ok_or_else(|| invalid(format!("git_panel {field} must be boolean")))
        })
        .transpose()
        .map(|flag| flag.unwrap_or(false))
}

fn read(root: &Path, args: &[&str], cancel: &AtomicBool) -> Result<String> {
    git::read(root, args, cancel).map_err(failed)
}

fn patch(root: &Path, staged: bool, path: Option<&str>, cancel: &AtomicBool) -> Result<String> {
    let mut args = vec!["diff"];
    if staged {
        args.push("--cached");
    }
    args.extend(DIFF);
    args.push("--");
    args.extend(path);
    read(root, &args, cancel)
}

struct Snapshot {
    branch: String,
    parent: String,
    entries: String,
    diff: String,
    index: git::CapturedIndex,
}

impl Snapshot {
    fn matches(&self, other: &Self) -> bool {
        self.branch == other.branch
            && self.parent == other.parent
            && self.entries == other.entries
            && self.diff == other.diff
    }

    fn capture(root: &Path, amend: bool, cancel: &AtomicBool) -> Result<Self> {
        let branch = read(
            root,
            &["symbolic-ref", "--no-recurse", "--quiet", "HEAD"],
            cancel,
        )?
        .trim_end()
        .to_owned();
        if !branch.starts_with("refs/heads/") {
            return Err(refused("Commits require a checked-out local branch"));
        }
        let parent = read(
            root,
            &["rev-parse", "--verify", "--end-of-options", &branch],
            cancel,
        )?
        .trim_end()
        .to_owned();
        if !git::valid_oid(&parent) {
            return Err(refused("Cannot resolve the reviewed branch"));
        }
        let entries = read(root, &["ls-files", "--stage", "-z"], cancel)?;
        if entries.len() > INDEX_LIMIT
            || entries.contains('\u{fffd}')
            || (!entries.is_empty() && !entries.ends_with('\0'))
        {
            return Err(refused(
                "The staged index is too large or cannot be represented exactly",
            ));
        }
        for entry in entries.split_terminator('\0') {
            let Some((header, _)) = entry.split_once('\t') else {
                return Err(refused("Invalid Git index entry"));
            };
            if !header.ends_with(" 0") {
                return Err(refused(
                    "Resolve conflicted index entries before committing",
                ));
            }
        }
        let index = git::CapturedIndex::from_entries(root, &entries, cancel).map_err(failed)?;
        let mut args = vec!["diff", "--cached", "--ita-invisible-in-index"];
        args.extend(DIFF);
        args.extend([parent.as_str(), "--"]);
        let diff = index.read(&args, cancel).map_err(failed)?;
        // The manifest contains modes, ids and paths, not index flags. In particular, a
        // `git add -N` entry must not become a staged empty file in the private index.
        // Also fail closed if a concurrent index change made the capture inconsistent.
        if read(root, &args, cancel)? != diff {
            return Err(coded(
                ErrorCode::Conflict,
                "The staged index changed or cannot be reproduced exactly; check for intent-to-add entries and retry",
            ));
        }
        if !amend || !diff.is_empty() {
            exact_patch(&diff)?;
        }
        Ok(Self {
            branch,
            parent,
            entries,
            diff,
            index,
        })
    }
}

fn exact_patch(diff: &str) -> Result<()> {
    if diff.is_empty() {
        return Err(refused(
            "No changes to review. Stage changes first, or check the selected file and area.",
        ));
    }
    if diff.len() > TEXT_LIMIT || diff.contains('\u{fffd}') {
        return Err(refused(
            "The change is too large or cannot be shown exactly for review",
        ));
    }
    Ok(())
}

#[derive(PartialEq, Eq)]
enum IndexEdit {
    Tracked(String),
    Untracked(git::UntrackedFile),
}

impl IndexEdit {
    fn capture(root: &Path, path: &str, reverse: bool, cancel: &AtomicBool) -> Result<Self> {
        // A literal path can also match a directory. Never allow a subtree selection.
        let tracked = read(root, &["ls-files", "-z", "--", path], cancel)?;
        if tracked.strip_suffix('\0') == Some(path) {
            let diff = patch(root, reverse, Some(path), cancel)?;
            exact_patch(&diff)?;
            Ok(Self::Tracked(diff))
        } else if tracked.is_empty() && !reverse {
            git::UntrackedFile::capture(root, path, TEXT_LIMIT, cancel)
                .map(Self::Untracked)
                .map_err(refused)
        } else {
            Err(refused(
                "Select one file, not a directory or a conflicted entry",
            ))
        }
    }
}

fn approved(ui: &mut dyn Ui, cancel: &AtomicBool, label: &str, summary: &str) -> bool {
    !cancel.load(Ordering::Acquire)
        && matches!(
            ui.approve_with_cancel(label, &safe_display(summary), cancel),
            Decision::Allow
        )
        && !cancel.load(Ordering::Acquire)
}

fn safe_display(text: &str) -> String {
    text.chars()
        .flat_map(|c| {
            if (c.is_control() && !matches!(c, '\n' | '\t'))
                || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
            {
                c.escape_default().collect::<Vec<_>>()
            } else {
                vec![c]
            }
        })
        .collect()
}

fn response(action: &str, root: &Path, text: String) -> Value {
    let mut end = text.len().min(TEXT_LIMIT);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    json!({"action":action,"repo":safe_display(&root.display().to_string()),"text":safe_display(&text[..end]),"truncated":end < text.len()})
}

fn commit_message(text: &str) -> Result<()> {
    if text.trim().is_empty() || text.len() > MESSAGE_LIMIT || text.contains('\0') {
        return Err(invalid("Commit message must contain text and fit in 8 KiB"));
    }
    Ok(())
}

pub(super) fn handle(
    agent: &Agent<'_>,
    ui: &mut dyn Ui,
    cancel: &AtomicBool,
    params: &Value,
) -> Result<Value> {
    let action =
        value(params, "action", 32)?.ok_or_else(|| invalid("git_panel requires an action"))?;
    let fields: &[&str] = match action {
        "panel" | "status" | "log" | "commit" => &["action", "repo"],
        "diff" | "discard" => &["action", "repo", "path", "staged"],
        "revision" => &["action", "repo", "rev"],
        "stage" | "unstage" => &["action", "repo", "path"],
        "stage_hunk" | "unstage_hunk" => &["action", "repo", "path", "hunk"],
        "stage_lines" | "unstage_lines" => &["action", "repo", "path", "hunk", "lines"],
        "preview" | "generate_commit" => &["action", "repo", "model", "context", "json"],
        "create_commit" | "amend_commit" => &["action", "repo", "message"],
        _ => return Err(invalid("Unknown git_panel action")),
    };
    check_keys(params, fields, "git_panel")?;
    let config = agent.effective_config();
    let mutate = matches!(
        action,
        "stage"
            | "unstage"
            | "stage_hunk"
            | "unstage_hunk"
            | "stage_lines"
            | "unstage_lines"
            | "discard"
            | "create_commit"
            | "amend_commit"
            | "generate_commit"
    );
    if mutate
        && (agent.plan_mode()
            || !agent.modes().vibe_allows("git")
            || agent.approval() == Approval::Readonly
            || config.sandbox.mode == SandboxMode::Strict
            || !ui.interactive_input()
            || crate::collab::room::is_guest())
    {
        return Err(refused(
            "Reviewed Git writes require an interactive owner and a writable session",
        ));
    }
    if action == "preview" && (!ui.interactive_input() || crate::collab::room::is_guest()) {
        return Err(refused(
            "Model generation requires interactive owner review of the staged data",
        ));
    }
    if mutate && !config.git.bypass_hooks {
        return Err(refused(
            "Shared Git writes never run repository hooks or signing programs. Use the native Git flow, or set git.bypass_hooks explicitly if you intend to skip both.",
        ));
    }
    let layout = agent
        .layout()
        .ok_or_else(|| refused("Git panel requires a project layout"))?;
    layout.ensure_project_outside_storage()?;
    let scope = agent.workspace().root().canonicalize()?;
    let mut repo = Repo::new(&scope, config);
    if let Some(folder) = value(params, "repo", 4096)? {
        repo = repo.select(folder);
    }
    let repo = repo.at_repository_root().map_err(refused)?;
    let root = repo.root().canonicalize()?;
    if !root.starts_with(&scope) {
        return Err(refused("Git repository is outside the active workspace"));
    }
    let root = root.as_path();
    let path = value(params, "path", 4096)?;
    if path.is_some_and(|path| {
        Path::new(path)
            .components()
            .any(|part| !matches!(part, Component::Normal(_)))
            || path.ends_with('/')
            || path.ends_with('\\')
    }) {
        return Err(invalid("Use a literal, repository-relative file path"));
    }
    if mutate {
        git::check_checkout(root).map_err(refused)?;
    }
    let text = match action {
        "panel" | "status" => read(
            root,
            &[
                "status",
                "--short",
                "--branch",
                "--untracked-files=all",
                "--ignore-submodules=dirty",
            ],
            cancel,
        )?,
        "log" => read(
            root,
            &[
                "log",
                "--max-count=50",
                "--format=%h %s",
                "--no-color",
                "--no-notes",
                "--no-show-signature",
                "--",
            ],
            cancel,
        )?,
        "diff" => patch(root, boolean(params, "staged")?, path, cancel)?,
        "commit" => patch(root, true, None, cancel)?,
        "revision" => {
            let rev = value(params, "rev", 1024)?
                .filter(|rev| !rev.starts_with('-'))
                .ok_or_else(|| invalid("Expected a commit revision, not a Git option"))?;
            let oid = read(
                root,
                &[
                    "rev-parse",
                    "--verify",
                    "--end-of-options",
                    &format!("{rev}^{{commit}}"),
                ],
                cancel,
            )?;
            let oid = oid.trim_end();
            if !git::valid_oid(oid) {
                return Err(failed("Git did not resolve a commit id"));
            }
            let mut args = vec![
                "show",
                "--no-notes",
                "--no-show-signature",
                "--format=fuller",
            ];
            args.extend(DIFF);
            args.extend([oid, "--"]);
            read(root, &args, cancel)?
        }
        "stage" | "unstage" => {
            let path = path.ok_or_else(|| invalid("Stage and unstage require one file path"))?;
            let reverse = action == "unstage";
            let version = git::IndexVersion::capture(root, cancel).map_err(refused)?;
            let edit = IndexEdit::capture(root, path, reverse, cancel)?;
            let contents = match &edit {
                IndexEdit::Tracked(diff) => format!("Apply exactly this patch:\n\n{diff}"),
                IndexEdit::Untracked(file) => format!(
                    "Stage these exact UTF-8 bytes ({} bytes, mode {}), without normalization.\n\n--- file contents ---\n{}\n--- end file contents ---",
                    file.text().len(),
                    file.mode(),
                    file.text()
                ),
            };
            let summary = format!(
                "{action} {path:?}\nRepository: {}\nHooks are disabled. No working-tree files are written.\n\n{contents}",
                root.display()
            );
            if !approved(ui, cancel, &format!("Git {action}"), &summary) {
                return Ok(response(
                    action,
                    root,
                    "Not approved; the index was not changed.".into(),
                ));
            }
            let lock = version
                .lock(cancel)
                .map_err(|error| coded(ErrorCode::Conflict, error))?;
            if !IndexEdit::capture(root, path, reverse, cancel).is_ok_and(|current| current == edit)
            {
                return Err(coded(
                    ErrorCode::Conflict,
                    "The selected file or patch changed while awaiting approval; nothing applied",
                ));
            }
            match edit {
                IndexEdit::Tracked(diff) => lock.apply_cached(&diff, reverse, cancel),
                IndexEdit::Untracked(file) => lock.stage_untracked(&file, cancel),
            }
            .map_err(failed)?;
            format!("{} {path:?}.", if reverse { "Unstaged" } else { "Staged" })
        }
        "stage_hunk" | "unstage_hunk" | "stage_lines" | "unstage_lines" => {
            let path = path.ok_or_else(|| invalid("{action} requires one file path"))?;
            let hunk = params
                .get("hunk")
                .and_then(Value::as_u64)
                .and_then(|n| usize::try_from(n).ok())
                .ok_or_else(|| invalid("hunk must be a non-negative integer index"))?;
            let line_mode = matches!(action, "stage_lines" | "unstage_lines");
            let picks: Vec<usize> = if line_mode {
                let items = params
                    .get("lines")
                    .and_then(Value::as_array)
                    .filter(|arr| !arr.is_empty())
                    .ok_or_else(|| invalid("lines must be a non-empty array of line indices"))?;
                items
                    .iter()
                    .map(|v| {
                        v.as_u64()
                            .and_then(|n| usize::try_from(n).ok())
                            .ok_or_else(|| invalid("lines entries must be non-negative integers"))
                    })
                    .collect::<Result<Vec<_>>>()?
            } else {
                Vec::new()
            };
            let reverse = matches!(action, "unstage_hunk" | "unstage_lines");
            let capture_patch = || -> Result<String> {
                let diff = patch(root, reverse, Some(path), cancel)?;
                if diff.trim().is_empty() {
                    return Err(invalid("No diff hunks available for that file"));
                }
                if line_mode {
                    crate::tools::vcs::git_patch::line_patch(&diff, hunk, &picks, reverse)
                        .ok_or_else(|| invalid("Selected lines contain no stageable changes"))
                } else {
                    let doc = crate::git_panel::parse_diff(&diff);
                    crate::git_panel::hunk_patch(&doc, hunk)
                        .ok_or_else(|| invalid("Hunk index out of range"))
                }
            };
            let version = git::IndexVersion::capture(root, cancel).map_err(refused)?;
            let selected_patch = capture_patch()?;
            let summary = format!(
                "{action} {path:?} (hunk {hunk})\nRepository: {}\nHooks are disabled. No working-tree files are written.\n\nApply exactly this patch:\n\n{selected_patch}",
                root.display()
            );
            if !approved(ui, cancel, &format!("Git {action}"), &summary) {
                return Ok(response(
                    action,
                    root,
                    "Not approved; the index was not changed.".into(),
                ));
            }
            let lock = version
                .lock(cancel)
                .map_err(|error| coded(ErrorCode::Conflict, error))?;
            if !capture_patch().is_ok_and(|current| current == selected_patch) {
                return Err(coded(
                    ErrorCode::Conflict,
                    "The selected hunk changed while awaiting approval; nothing applied",
                ));
            }
            // `line_patch` already produces an inverted patch when `reverse` is true.
            lock.apply_cached(&selected_patch, reverse && !line_mode, cancel)
                .map_err(failed)?;
            format!(
                "{} {} of {path:?}.",
                if reverse { "Unstaged" } else { "Staged" },
                if line_mode {
                    format!("selected lines in hunk {hunk}")
                } else {
                    format!("hunk {hunk}")
                }
            )
        }
        "discard" => {
            let path = path.ok_or_else(|| invalid("Discard requires one file path"))?;
            let staged = boolean(params, "staged")?;
            let area = if staged {
                crate::git_panel::Area::Staged
            } else {
                crate::git_panel::Area::Unstaged
            };
            let status = repo.status().map_err(failed)?;
            let change = status
                .into_iter()
                .find(|entry| entry.area == area && entry.path == path)
                .ok_or_else(|| {
                    coded(
                        ErrorCode::NotFound,
                        format!(
                            "No {} change found for {path:?}",
                            if staged { "staged" } else { "unstaged" }
                        ),
                    )
                })?;
            let preview = patch(root, staged, Some(path), cancel).unwrap_or_default();
            let summary = format!(
                "discard {path:?} ({})\nRepository: {}\nThis permanently discards local changes for this file.\n\n{preview}",
                if staged {
                    "staged + worktree"
                } else {
                    "worktree"
                },
                root.display()
            );
            if !approved(ui, cancel, "Git discard", &summary) {
                return Ok(response(
                    action,
                    root,
                    "Not approved; no changes were discarded.".into(),
                ));
            }
            repo.discard(&change).map_err(failed)?;
            format!("Discarded {path:?}.")
        }
        "preview" | "create_commit" | "amend_commit" | "generate_commit" => {
            let amend = action == "amend_commit";
            let version = if mutate {
                Some(git::IndexVersion::capture(root, cancel).map_err(refused)?)
            } else {
                None
            };
            let snapshot = Snapshot::capture(root, amend, cancel)?;
            let original = amend
                .then(|| git::Amend::capture(root, &snapshot.parent, cancel))
                .transpose()
                .map_err(refused)?;
            let json_output = boolean(params, "json")?;
            let message = if action == "create_commit" || amend {
                value(params, "message", MESSAGE_LIMIT)?
                    .ok_or_else(|| invalid("Commit message is required"))?
                    .to_owned()
            } else {
                let model = value(params, "model", 512)?;
                let context = value(params, "context", MESSAGE_LIMIT)?;
                let config = resolve_commit_config(config, model);
                let diff_stat = |format| {
                    snapshot
                        .index
                        .read(
                            &[
                                "diff",
                                "--cached",
                                format,
                                "--no-renames",
                                "--ignore-submodules=dirty",
                                &snapshot.parent,
                                "--",
                            ],
                            cancel,
                        )
                        .map_err(failed)
                };
                let stat = diff_stat("--stat")?;
                let numstat = diff_stat("--numstat")?;
                let mut generation_context = crate::commit::repo_context::generation_context(root);
                generation_context.user_context = context.map(str::to_owned);
                let destination = model.unwrap_or("the configured commit model");
                let transfer = format!(
                    "Allow {destination} and configured fallbacks to receive these inputs for message generation? The route may be hosted, including for a preview. This does not authorize Git writes.\n\nStaged patch:\n{}\n\nDiff statistics:\n{stat}{numstat}\nRepository and user context:\n{generation_context:#?}",
                    snapshot.diff
                );
                if transfer.len() > 2 * TEXT_LIMIT {
                    return Err(refused(
                        "Message generation inputs exceed the bounded review limit",
                    ));
                }
                if !approved(
                    ui,
                    cancel,
                    "Git commit message generation (send staged data)",
                    &transfer,
                ) {
                    return Ok(response(
                        action,
                        root,
                        "Not approved; no data sent to a model and no commit created.".into(),
                    ));
                }
                let generated = generate(
                    &config,
                    &GenerationConfig::from_settings(&config.commit),
                    GenerationInput {
                        diff: &snapshot.diff,
                        stat: &stat,
                        numstat: &numstat,
                        context: &generation_context,
                    },
                )
                .map_err(failed)?;
                let message = format_conventional_commit(&generated.commit);
                if action == "preview" {
                    if !snapshot.matches(&Snapshot::capture(root, false, cancel)?) {
                        return Err(coded(
                            ErrorCode::Conflict,
                            "The staged changes moved during message generation; generate a new preview",
                        ));
                    }
                    let text = if json_output {
                        json!({"dry_run":true,"message":message,"warning":generated.validation_error}).to_string()
                    } else if let Some(warning) = generated.validation_error {
                        format!("{message}\n\nValidation warning: {warning}\nNo commit created.")
                    } else {
                        format!("{message}\n\nPreview only; no commit created.")
                    };
                    return Ok(response(action, root, text));
                }
                if let Some(warning) = generated.validation_error {
                    return Err(refused(format!(
                        "Generated message failed validation: {warning}"
                    )));
                }
                message
            };
            commit_message(&message)?;
            let operation = if let Some(original) = &original {
                let parents = if original.parents().is_empty() {
                    "none (root commit)".into()
                } else {
                    original.parents().join(", ")
                };
                format!(
                    "Rewrite branch {} by replacing its tip {}. This changes local history, preserves the original author and parents ({parents}), and does not update any remote.",
                    snapshot.branch, snapshot.parent
                )
            } else {
                format!(
                    "Create a commit on {} with parent {}.",
                    snapshot.branch, snapshot.parent
                )
            };
            let diff = if snapshot.diff.is_empty() {
                "(none; new message only)"
            } else {
                &snapshot.diff
            };
            let summary = format!(
                "{operation}\nRepository: {}\nRepository hooks and commit signing are disabled. No push or changelog updates.\n\nMessage:\n{message}\n\nStaged changes relative to the current tip:\n{diff}",
                root.display(),
            );
            if !approved(
                ui,
                cancel,
                if amend { "Git amend" } else { "Git commit" },
                &summary,
            ) {
                return Ok(response(
                    action,
                    root,
                    "Not approved; no commit was created.".into(),
                ));
            }
            let version = version.expect("only writes reach Git ref publication");
            let lock = version
                .lock(cancel)
                .map_err(|error| coded(ErrorCode::Conflict, error))?;
            if !Snapshot::capture(root, amend, cancel)
                .is_ok_and(|current| snapshot.matches(&current))
            {
                return Err(coded(
                    ErrorCode::Conflict,
                    "The staged changes or branch moved while awaiting approval; no commit created",
                ));
            }
            let oid = lock
                .commit_tree(
                    &snapshot.branch,
                    &snapshot.parent,
                    &snapshot.index,
                    &message,
                    original.as_ref(),
                    cancel,
                )
                .map_err(failed)?;
            if json_output {
                json!({"committed":true,"sha":oid,"message":message}).to_string()
            } else {
                format!(
                    "{} {oid} on {}. No push; hooks and signing were skipped.",
                    if amend {
                        "Amended tip to"
                    } else {
                        "Created commit"
                    },
                    snapshot.branch
                )
            }
        }
        _ => unreachable!(),
    };
    let mut result = response(action, root, text);
    if action == "panel"
        && let Some(folder) = params.get("repo")
    {
        result["selection"] = folder.clone();
    }
    Ok(result)
}

#[cfg(test)]
mod tests;
