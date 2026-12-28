//! Native controller reads and writes that give a client the rows the terminal prints for
//! `/hooks`, `/ssh`, `/wt list` and `dial --from-claude|--from-codex`: the configured lifecycle
//! hooks with the event names they may use, every addressable SSH host, the repository's
//! worktrees, and foreign transcripts for this project with their import. Hooks and SSH hosts
//! are edited through `set_setting`/`reset_setting` (`hooks`, `ssh_hosts.<name>`), which already
//! own validation and locked publication.
use super::{coded, invalid};
use crate::cli::session_import::{self, Candidate, Source};
use crate::config::Config;
use crate::config::paths::Layout;
use crate::tools::vcs::git;
use anyhow::Result;
use dial_protocol::ErrorCode;
use serde_json::{Value, json};
use std::path::Path;
use std::time::UNIX_EPOCH;

fn object(params: &Value, method: &str) -> Result<()> {
    if params.is_null() || params.is_object() {
        Ok(())
    } else {
        Err(invalid(format!("{method} params must be an object")))
    }
}

/// `list_hooks`: the saved hooks in order, each with its effective failure mode, and the
/// canonical event names a new hook may use.
pub(in crate::rpc) fn hooks(config: &Config) -> Result<Value> {
    let hooks: Vec<Value> = config
        .hooks
        .iter()
        .map(|hook| {
            let mut row = serde_json::to_value(hook)?;
            let canonical = crate::config::hooks::canonical(&hook.event);
            row["fails_closed"] = json!(hook.fail_closed.unwrap_or(canonical == "pre_tool_use"));
            Ok(row)
        })
        .collect::<Result<_>>()?;
    Ok(json!({"hooks": hooks, "events": crate::config::hooks::EVENTS}))
}

/// `ssh_hosts`: `~/.ssh/config` aliases merged with `[ssh_hosts]`; a configured entry wins.
/// `origin` is `dial` for a configured host (removable with `reset_setting`) or `ssh_config`.
pub(in crate::rpc) fn ssh_hosts(config: &Config) -> Result<Value> {
    let hosts = match crate::config::paths::home_dir() {
        Some(home) => crate::tools::integrations::ssh::resolve_hosts(&home, &config.ssh_hosts),
        None => crate::tools::integrations::ssh::resolve_hosts(Path::new(""), &config.ssh_hosts),
    };
    let rows: Vec<Value> = hosts
        .iter()
        .map(|host| {
            let configured = host.source.as_os_str().is_empty();
            json!({
                "name": host.alias,
                "host": host.hostname.as_deref().unwrap_or(&host.alias),
                "user": host.user,
                "port": host.port,
                "key": host.identity_file,
                "origin": if configured { "dial" } else { "ssh_config" },
                "source": (!configured).then(|| host.source.display().to_string()),
            })
        })
        .collect();
    Ok(json!({"hosts": rows}))
}

/// `list_changes`: the terminal's Git snapshot, as structured paths and optional counts.
pub(in crate::rpc) fn changes(root: &Path, params: &Value) -> Result<Value> {
    object(params, "list_changes")?;
    if params.as_object().is_some_and(|params| !params.is_empty()) {
        return Err(invalid("list_changes takes no parameters"));
    }
    let files =
        crate::app::git::changed_files(root).map_err(|error| coded(ErrorCode::Failed, error))?;
    Ok(json!({"files": files}))
}

/// `list_worktrees`: the repository's worktrees, primary checkout first; `current` marks the one
/// this engine runs in. Outside a repository the list is empty and `repository` is false.
pub(in crate::rpc) fn worktrees(root: &Path) -> Result<Value> {
    let trees = match git::worktree_list(root) {
        Ok(trees) => trees,
        Err(_) if !root.join(".git").exists() => {
            return Ok(json!({"repository": false, "worktrees": []}));
        }
        Err(error) => return Err(coded(ErrorCode::Failed, error)),
    };
    let here = dunce_canonical(root);
    let rows: Vec<Value> = trees
        .iter()
        .enumerate()
        .map(|(index, tree)| {
            let canonical = tree.path.canonicalize().ok();
            json!({
                "path": tree.path.display().to_string(),
                "handoff_path": canonical.as_ref().and_then(|path| path.to_str()),
                "branch": tree.branch,
                "head": tree.head,
                "primary": index == 0,
                "current": canonical.as_ref() == Some(&here),
                "bare": tree.bare,
                "detached": tree.detached,
                "locked": tree.locked,
            })
        })
        .collect();
    Ok(json!({"repository": true, "worktrees": rows}))
}

/// Params of `create_worktree`.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateWorktree {
    #[serde(default)]
    branch: String,
    #[serde(default)]
    carry_changes: bool,
    confirm: bool,
}

/// `create_worktree`: a new branch and folder beside the repository. Unlike `/wt create`, no session
/// moves and the source checkout is never cleaned; repository hooks and filters never run.
pub(in crate::rpc) fn create_worktree(layout: &Layout, params: &Value) -> Result<Value> {
    let args: CreateWorktree = crate::rpc::decode_params(params)?;
    if !args.confirm {
        return Err(coded(
            ErrorCode::Refused,
            "create_worktree needs confirm: true",
        ));
    }
    let root = &layout.project_root;
    let refused = |error: String| coded(ErrorCode::Refused, error);
    git::check_worktree_source(root).map_err(refused)?;
    let plan = git::plan_worktree(root, &args.branch).map_err(refused)?;
    std::fs::create_dir(&plan.path)?;
    let placed = Layout::with_user_dir(&plan.path, layout.user_dir.clone())
        .and_then(|placed| placed.ensure_project_outside_storage());
    let created = match placed {
        Ok(()) if args.carry_changes => {
            git::worktree_add_guarded_carry(root, &plan.path, &plan.branch)
        }
        Ok(()) => git::worktree_add_clean(root, &plan.path, &plan.branch).map(|()| false),
        Err(error) => Err(error.to_string()),
    };
    let carried = created.map_err(|error| {
        // Deletes only a folder that is still empty; a partial checkout stays for inspection.
        let _ = std::fs::remove_dir(&plan.path);
        refused(error)
    })?;
    Ok(json!({"path": plan.path, "branch": plan.branch, "carried_changes": carried}))
}

/// Params of `remove_worktree`.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RemoveWorktree {
    path: String,
    confirm: bool,
}

/// `remove_worktree`: deletes a linked worktree's folder, never its branch, and only when it holds
/// no changed, untracked or ignored files. `attached` are the folders this session works in.
pub(in crate::rpc) fn remove_worktree(
    layout: &Layout,
    attached: &[std::path::PathBuf],
    params: &Value,
) -> Result<Value> {
    let args: RemoveWorktree = crate::rpc::decode_params(params)?;
    if !args.confirm {
        return Err(coded(
            ErrorCode::Refused,
            "remove_worktree needs confirm: true",
        ));
    }
    if !Path::new(&args.path).is_absolute() {
        return Err(invalid("remove_worktree requires an absolute path"));
    }
    let root = &layout.project_root;
    let refused = |error: String| coded(ErrorCode::Refused, error);
    let tree = git::removable_worktree(root, &args.path).map_err(refused)?;
    if tree.locked {
        return Err(refused(
            "the worktree is locked; unlock it with git first".into(),
        ));
    }
    let real = dunce_canonical(&tree.path);
    if attached
        .iter()
        .any(|dir| dunce_canonical(dir).starts_with(&real))
    {
        return Err(refused(
            "this session works in that folder; remove it from the session's folders first".into(),
        ));
    }
    if crate::storage::coordination::in_use(layout, &tree.path)? {
        return Err(refused(
            "a Dial session is running in that worktree; close it first".into(),
        ));
    }
    git::worktree_remove_clean(root, &tree.path).map_err(refused)?;
    Ok(json!({"path": tree.path, "branch": tree.branch, "removed": true}))
}

fn dunce_canonical(path: &Path) -> std::path::PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn source(params: &Value, method: &str) -> Result<Source> {
    match params["source"].as_str() {
        Some("claude") => Ok(Source::Claude),
        Some("codex") => Ok(Source::Codex),
        _ => Err(invalid(format!(
            "{method} requires params.source claude or codex"
        ))),
    }
}

fn candidates(source: Source, project: &Path) -> Vec<Candidate> {
    let cwd = project.display().to_string();
    match source {
        Source::Claude => session_import::list_claude(&session_import::claude_root(), &cwd),
        Source::Codex => session_import::list_codex(&session_import::codex_root(), &cwd),
    }
}

/// `import_candidates`: the Claude Code or Codex transcripts recorded for this project.
pub(in crate::rpc) fn import_candidates(layout: &Layout, params: &Value) -> Result<Value> {
    object(params, "import_candidates")?;
    let source = source(params, "import_candidates")?;
    let rows: Vec<Value> = candidates(source, &layout.project_root)
        .iter()
        .map(|candidate| {
            json!({
                "id": candidate.id,
                "title": candidate.title,
                "path": candidate.path.display().to_string(),
                "modified": candidate
                    .modified
                    .duration_since(UNIX_EPOCH)
                    .map(|elapsed| elapsed.as_secs())
                    .unwrap_or(0),
            })
        })
        .collect();
    Ok(json!({"source": source.flag(), "candidates": rows}))
}

/// `import_session`: converts one listed transcript into a new Dial session. Only a path that
/// `import_candidates` lists for this project is accepted, so a caller cannot make the engine
/// read an arbitrary file.
pub(in crate::rpc) fn import_session(layout: &Layout, params: &Value) -> Result<Value> {
    object(params, "import_session")?;
    let source = source(params, "import_session")?;
    let wanted = params["path"]
        .as_str()
        .filter(|path| !path.is_empty())
        .ok_or_else(|| invalid("import_session requires params.path"))?;
    let candidate = candidates(source, &layout.project_root)
        .into_iter()
        .find(|candidate| candidate.path == Path::new(wanted))
        .ok_or_else(|| {
            coded(
                ErrorCode::NotFound,
                format!(
                    "{} transcript is not listed for this project: {wanted}",
                    source.label()
                ),
            )
        })?;
    let imported = session_import::import_file(layout, source, &candidate.path)
        .map_err(|error| coded(ErrorCode::Failed, format!("{error:#}")))?;
    Ok(json!({
        "session_id": imported.session.id().to_string(),
        "source_id": imported.source_id,
        "skipped": (!imported.skipped.is_empty()).then_some(imported.skipped),
    }))
}

/// `computer_status`: whether computer use is on in the saved configuration, the screenshot size
/// limit, and the native backend's probe (`capabilities`: backend and permission states) or why
/// it is unavailable on this machine, as `/computer status` reports them.
pub(in crate::rpc) fn computer_status(config: &Config) -> Value {
    use crate::computer;
    let enabled = config
        .integrations
        .iter()
        .any(|name| name == computer::NAME);
    let (capabilities, unavailable) = match computer::capabilities() {
        Ok(caps) => (caps, None),
        Err(reason) => (Value::Null, Some(reason)),
    };
    json!({
        "enabled": enabled,
        "background_only": config.computer_background_only,
        "max_width": computer::MAX_WIDTH,
        "max_height": computer::MAX_HEIGHT,
        "capabilities": capabilities,
        "unavailable": unavailable,
    })
}

// Use the running role, not pending settings. Do not expose endpoint URLs or account IDs.
fn hearing_role(config: &Config) -> Option<Value> {
    use crate::llm::model_config::LISTEN;
    let selection = config.role_selection(LISTEN)?;
    Some(json!({
        "model": selection.model_name(),
        "local": config.for_role(LISTEN).local_main_model(),
    }))
}

/// `replay_status`: apply the saved `replay` settings (starting or stopping the recorder now
/// rather than at the next agent build) and report what the screen replay buffer holds.
pub(in crate::rpc) fn replay_status(config: &Config, running: &Config) -> Value {
    crate::computer::replay::reconcile(config);
    let status = crate::tools::fs::system::screen::buffer().status();
    json!({
        "enabled": crate::computer::replay::enabled(config),
        "capture_paused": crate::computer::replay::capture_paused(),
        "recording": status.recording,
        "seconds": status.seconds,
        "frames": status.frames,
        "span_secs": status.span_secs,
        "error": status.error,
        "audio": status.audio,
        "audio_secs": status.audio_secs,
        "audio_error": status.audio_error,
        "microphone": status.microphone,
        "microphone_secs": status.microphone_secs,
        "microphone_error": status.microphone_error,
        "hearing_role": hearing_role(running),
    })
}

/// `replay_save`: a labelled contact sheet (JPEG, base64) of the last `seconds` of the screen
/// replay buffer, for a client to attach to the user's next message. Nothing is written to disk.
pub(in crate::rpc) fn replay_save(params: &Value) -> Result<Value> {
    object(params, "replay_save")?;
    let seconds = match &params["seconds"] {
        Value::Null => crate::config::replay::MAX_SECONDS,
        value => value
            .as_u64()
            .filter(|n| (1..=crate::config::replay::MAX_SECONDS).contains(n))
            .ok_or_else(|| invalid("replay_save seconds must be 1..600"))?,
    };
    let sheet = crate::tools::fs::system::screen::sheet(seconds)
        .map_err(|message| coded(ErrorCode::NotFound, message))?;
    let mut saved = json!({
        "media_type": "image/jpeg",
        "data": base64::Engine::encode(&base64::engine::general_purpose::STANDARD, &sheet.jpeg),
        "frames": sheet.frames,
        "span_secs": sheet.span_secs,
        "labels": sheet.lines,
    });
    // The sound goes as its own WAV so audio-capable models hear it and others get a transcript.
    if let Some((wav, secs)) = crate::tools::fs::system::screen::audio_wav(seconds) {
        saved["audio"] = json!({
            "media_type": "audio/wav",
            "data": base64::Engine::encode(&base64::engine::general_purpose::STANDARD, &wav),
            "secs": secs,
        });
    }
    Ok(saved)
}

/// The `runtime_update` wire value of a check status. Clients match these strings, so they are
/// spelled out here instead of following the Rust variant names.
fn runtime_status(status: crate::setup::deps::updates::Status) -> &'static str {
    use crate::setup::deps::updates::Status;
    match status {
        Status::Current => "Current",
        Status::Available => "Available",
        Status::Manual => "Manual",
        Status::Failed => "Failed",
    }
}

/// Codes a refused review or confirmation so a client can tell "review again" (`conflict`) and an
/// unknown id (`not_found`) from a real failure without reading the message. The text is kept.
fn runtime_refusal(error: anyhow::Error) -> anyhow::Error {
    use crate::setup::deps::updates::Refusal;
    let code = match error.downcast_ref::<Refusal>() {
        Some(Refusal::UnknownTool) => ErrorCode::NotFound,
        Some(Refusal::NotReviewed(_) | Refusal::StaleReceipt | Refusal::PlanChanged(_)) => {
            ErrorCode::Conflict
        }
        None => return error,
    };
    coded(code, error)
}

/// Installer output can contain commands, private paths and arbitrary subprocess text. Publish
/// only phase names and bounded numeric archive counters, never a review receipt or raw log.
fn runtime_phase(line: &str) -> Option<&str> {
    let line = line.trim();
    if crate::setup::deps::run::is_archive_progress(line) {
        return Some(line);
    }
    let lower = line.to_ascii_lowercase();
    [
        ("$ ", "Installing"),
        ("provisioning ", "Installing"),
        ("checking ", "Checking"),
        ("rechecking ", "Checking"),
        ("downloading", "Downloading"),
        ("archive verified", "Archive verified"),
        ("verifying ", "Verifying"),
        ("installing ", "Installing"),
        ("compiling ", "Compiling"),
        ("building ", "Building"),
        ("updating ", "Updating"),
    ]
    .into_iter()
    .find_map(|(prefix, phase)| lower.starts_with(prefix).then_some(phase))
}

/// Interactive runtime maintenance shares the terminal's ownership and revalidation checks.
pub(in crate::rpc) fn runtime_update(
    layout: &Layout,
    config: &Config,
    params: &Value,
    cancel: &std::sync::atomic::AtomicBool,
    emit: &mut dyn FnMut(Value),
) -> Result<Value> {
    use crate::setup::deps::{Env, updates};
    if config.sandbox.mode == crate::config::types::SandboxMode::Strict
        || !config.sandbox.allow_network
    {
        return Err(coded(
            ErrorCode::Refused,
            "Runtime updates require network access",
        ));
    }
    let env = Env::current(&layout.user_dir);
    match params["action"].as_str() {
        Some("check") => {
            let report = updates::check(&env, cancel)?;
            let rows: Vec<_> = report
                .rows
                .into_iter()
                .map(
                    |r| json!({"id": r.id, "status": runtime_status(r.status), "detail": r.detail}),
                )
                .collect();
            Ok(json!({"rows": rows}))
        }
        Some("review") => {
            let id = params["id"]
                .as_str()
                .ok_or_else(|| invalid("Missing runtime id"))?;
            let (detail, receipt) = updates::review(id, &env).map_err(runtime_refusal)?;
            Ok(json!({"detail": detail, "receipt": receipt}))
        }
        Some("apply") => {
            let id = params["id"]
                .as_str()
                .ok_or_else(|| invalid("Missing runtime id"))?;
            let receipt = params["receipt"]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| invalid("Confirm a reviewed update first"))?;
            let progress_id = params
                .get("progress_id")
                .map(|value| {
                    value
                        .as_u64()
                        .filter(|n| (1..=9_007_199_254_740_991).contains(n))
                        .ok_or_else(|| invalid("Invalid runtime progress id"))
                })
                .transpose()?;
            let mut last = String::new();
            let detail = updates::update_reviewed(id, &env, Some(receipt), cancel, &mut |line| {
                if let Some(progress_id) = progress_id
                    && let Some(message) = runtime_phase(line)
                    && message != last
                {
                    emit(json!({"event":"runtime_update_progress", "progress_id":progress_id, "message":message}));
                    message.clone_into(&mut last);
                }
            }).map_err(runtime_refusal)?;
            Ok(json!({"detail": detail}))
        }
        _ => Err(invalid("Choose check, review or apply")),
    }
}

/// `doctor`: optional capability installation status and memory configuration notes, matching
/// `dial doctor --json`.
pub(in crate::rpc) fn doctor(
    layout: &Layout,
    config: Option<&Config>,
    params: &Value,
) -> Result<Value> {
    object(params, "doctor")?;
    let all = match params.get("all") {
        None | Some(Value::Null) => true,
        Some(Value::Bool(flag)) => *flag,
        Some(_) => return Err(invalid("doctor params.all must be a boolean")),
    };
    let env = crate::setup::deps::Env::for_layout(layout);
    let rows = crate::setup::deps::report(&env);
    let mut capabilities = Vec::new();
    let mut runtimes = std::collections::BTreeMap::new();
    let mut missing = 0usize;
    for row in rows {
        use crate::setup::deps::Status;
        let capability = crate::setup::deps::plan::capability_json(&row, &env);
        let runtime_status = match row.status {
            Status::Ready => dial_protocol::CapabilityStatus::available(row.detail.clone()),
            Status::Unavailable => dial_protocol::CapabilityStatus::unsupported(row.detail.clone()),
            Status::Missing => {
                missing += 1;
                let remediation = capability["setupBlocker"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&row.detail);
                dial_protocol::CapabilityStatus::requires_setup(row.detail.clone(), remediation)
            }
        };
        runtimes.insert(row.id.to_owned(), runtime_status);
        if row.status != Status::Ready && !all {
            continue;
        }
        capabilities.push(capability);
    }
    let model_capabilities = config.and_then(|cfg| {
        let name = cfg.model_profile.as_deref()?;
        let profile = cfg.model_profiles.get(name)?;
        let provider_matches = cfg
            .provider
            .as_deref()
            .is_some_and(|provider| provider == profile.provider);
        (provider_matches && profile.model == cfg.model)
            .then(|| profile.capabilities.to_protocol_capabilities())
    });
    let resolved = dial_core::platform::capabilities::resolve(
        dial_protocol::EnvironmentScope::Host,
        model_capabilities,
        runtimes,
    );
    let mut notes = Vec::new();
    if !all && missing > 0 {
        notes.push(format!(
            "Not set up: {missing} optional capabilit{}; `dial doctor --all` lists them with their setup commands.",
            if missing == 1 { "y" } else { "ies" }
        ));
    }
    let memory_note = match config {
        Some(cfg) => crate::setup::memory::doctor_text(cfg),
        None => "Memory: settings could not be read.".to_owned(),
    };
    notes.extend(
        memory_note
            .lines()
            .map(|line| line.trim_end().to_owned())
            .filter(|line| !line.is_empty()),
    );
    let none = std::collections::BTreeMap::new();
    let debuggers = crate::tools::code::dap::project_debuggers(
        config.map_or(&none, |config| &config.dap),
        &layout.project_root,
    );
    Ok(json!({
        "capabilities": capabilities,
        "notes": notes,
        "debuggers": debuggers,
        "resolved": resolved,
    }))
}

/// `diagnostic_report`: the redacted text of `/debug report`.
pub(in crate::rpc) fn diagnostic_report(
    layout: &Layout,
    config: &Result<Config>,
    params: &Value,
) -> Result<Value> {
    object(params, "diagnostic_report")?;
    Ok(json!({"text": crate::support_report::text(layout, config)}))
}

/// `use_executable`: save (or, with a null `path`, forget) an existing executable for a local model
/// server, as `/setup <id> use <path>` does. Checking it runs the program, so it needs `confirm`.
pub(in crate::rpc) fn use_executable(layout: &Layout, params: &Value) -> Result<Value> {
    use crate::setup::deps::{self, run};
    super::check_keys(params, &["id", "path", "confirm"], "use_executable")?;
    if params["confirm"] != true {
        return Err(invalid(
            "use_executable runs the chosen program to check it; ask the user, then send it again with confirm: true",
        ));
    }
    let id = params["id"]
        .as_str()
        .ok_or_else(|| invalid("params.id must name a capability"))?;
    let path = match params.get("path") {
        Some(Value::Null) => None,
        Some(Value::String(path)) => Some(Path::new(path)),
        _ => {
            return Err(invalid(
                "params.path must be a full path, or null to stop using one",
            ));
        }
    };
    if deps::recipe(id).is_none() {
        return Err(coded(
            ErrorCode::NotFound,
            format!("unknown capability {id}"),
        ));
    }
    if !run::takes_executable(id) {
        return Err(invalid(
            "this capability does not take an existing executable",
        ));
    }
    let env = deps::Env::for_layout(layout);
    let detail = run::choose_executable(&env, id, path)
        .map_err(|error| coded(ErrorCode::Failed, format!("{error:#}")))?;
    Ok(json!({"detail": detail}))
}

/// `commit_preview`: generate a commit message preview for the staged changes without creating a
/// commit (`dial commit --dry-run --no-changelog --json`).
pub(in crate::rpc) fn commit_preview(
    layout: &Layout,
    config: &Config,
    params: &Value,
) -> Result<Value> {
    object(params, "commit_preview")?;
    let model = match params.get("model") {
        None | Some(Value::Null) => None,
        Some(Value::String(m)) if !m.is_empty() => Some(m.clone()),
        Some(_) => {
            return Err(invalid(
                "commit_preview params.model must be a non-empty string",
            ));
        }
    };
    // The preview only describes what is staged; changelog entries would be neither shown nor saved.
    let mut args = ["--dry-run", "--no-changelog", "--json"]
        .map(str::to_owned)
        .to_vec();
    if let Some(m) = model {
        args.push("--model".to_owned());
        args.push(m);
    }
    let parsed = crate::commit::cli::parse_commit_args(&args)
        .map_err(|error| invalid(error.to_string()))?
        .ok_or_else(|| {
            coded(
                ErrorCode::InternalError,
                "commit_preview args returned help",
            )
        })?;
    let outcome = crate::commit::run::run_commit_command(
        &parsed,
        &layout.project_root,
        config,
        &crate::commit::backend::ProviderBackend,
        &mut |_: &str| true,
    )
    .map_err(|error| coded(ErrorCode::Failed, format!("{error:#}")))?;
    Ok(outcome.to_json())
}

/// `share_session`: encrypt and upload a session share link, matching `dial share --json`.
pub(in crate::rpc) fn share_session(
    layout: &Layout,
    config: &Config,
    params: &Value,
) -> Result<Value> {
    use crate::storage::share::{self, Destination};
    object(params, "share_session")?;
    let confirmed = match params.get("confirm") {
        None => false, // Preserve legacy native stdio behavior.
        Some(Value::Bool(true)) => true,
        Some(_) => {
            return Err(invalid(
                "share_session requires confirm: true when supplied",
            ));
        }
    };
    let session_id = match params.get("session_id") {
        None | Some(Value::Null) => None,
        Some(Value::String(id)) if !id.is_empty() => Some(id.as_str()),
        Some(_) => {
            return Err(invalid(
                "share_session params.session_id must be a non-empty string",
            ));
        }
    };
    let gist = match params.get("gist") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(flag)) => *flag,
        Some(_) => return Err(invalid("share_session params.gist must be a boolean")),
    };
    let whole_journal = match params.get("whole_journal") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(flag)) => *flag,
        Some(_) => {
            return Err(invalid(
                "share_session params.whole_journal must be a boolean",
            ));
        }
    };
    let endpoint = match params.get("endpoint") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.clone()),
        Some(_) => return Err(invalid("share_session params.endpoint must be a string")),
    };
    let selected = if confirmed {
        let id =
            session_id.ok_or_else(|| invalid("confirmed share requires an exact session id"))?;
        super::sessions::find(layout, id)?
    } else if let Some(id) = session_id {
        let mut matching = crate::storage::session::Session::find_prefix(layout, id)
            .map_err(|error| coded(ErrorCode::Failed, format!("{error:#}")))?
            .into_iter();
        let info = matching.next().ok_or_else(|| {
            coded(
                ErrorCode::NotFound,
                format!("no session in this project starts with {id:?}"),
            )
        })?;
        if let Some(other) = matching.next() {
            return Err(invalid(format!(
                "session prefix {id:?} matches {} and {}; use a longer id",
                info.id, other.id
            )));
        }
        info
    } else {
        crate::storage::session::Session::list_newest(layout, 1)
            .map_err(|error| coded(ErrorCode::Failed, format!("{error:#}")))?
            .into_iter()
            .next()
            .ok_or_else(|| coded(ErrorCode::NotFound, "there are no sessions to share"))?
    };
    let scope = if whole_journal {
        crate::storage::share::Scope::WholeJournal
    } else {
        crate::storage::share::Scope::ActiveBranch
    };
    let fitted = share::prepare(&selected.path, scope)
        .map_err(|error| coded(ErrorCode::Failed, format!("{error:#}")))?;
    let server = share::server_url(endpoint.as_deref(), &config.share.server_url);
    let destination = match Destination::selected(gist, server.as_deref()) {
        Some(destination) => destination,
        None if !confirmed => Destination::Gist,
        None => {
            return Err(coded(
                ErrorCode::Refused,
                "configure a share server or explicitly select gist",
            ));
        }
    };
    let link = destination.upload(&fitted.share).map_err(|error| {
        if confirmed {
            // The provider error may contain a credential-bearing URL or an untrusted body.
            coded(
                ErrorCode::Failed,
                "upload could not be confirmed; inspect the destination before retrying",
            )
        } else {
            coded(ErrorCode::Failed, format!("{error:#}"))
        }
    })?;
    Ok(json!({
        "url": link,
        "notes": fitted.link_notes(),
    }))
}

#[cfg(test)]
mod tests;
