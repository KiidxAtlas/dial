//! In-session access to features that were reachable only from the command line.
//!
//! - Launch-scoped modes: `/advisor` and `/external-thinking` toggle the same
//!   per-process switches as `--advisor` and `--external-thinking`.
//! - Maintenance subcommands: `/gc`, `/anonymize`, `/images`, `/update`, `/benchmark` and
//!   `/schedule run` run the matching `dial <subcommand>` as a background job. Its output streams
//!   into the transcript instead of the terminal the TUI owns, and Esc-style cancellation kills it.
//! - `/schedule list|add|remove|log` edits the project's schedules directly.
//! - `/relay start|stop|status` runs a local collaboration relay for `/collab` in the background.
//! - `/hooks` lists the configured lifecycle hooks.
//! - `/weights` shows stored weight results and opens their loopback dashboard at once;
//!   `/weights improve [--with MODEL] GOAL` has a model (picked when others are configured) run
//!   the whole edit loop on the current model's weights for a goal in plain words;
//!   `/weights map|stats|activations|trace|experiment|generate|direction|edit|evaluate` runs
//!   `dial weights` as a background job, and `/weights promote NAME|revert` switches this
//!   project's model to an edited copy that passed its evaluation, or back to its base.
//!   `/weights analyze` first asks which model writes and rates the part explanations (the
//!   analyzed model itself or another configured chat model) when there is a choice.
use super::extensions::spawn_job_streaming;
use crate::agent::Agent;
use crate::app::{App, Shell, Step};
use crate::ui::overlay::palette::{ChoiceItem, ChoiceSpec};
use anyhow::{Context, Result, bail};
use std::ffi::OsString;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};

mod watch_launch;

pub(in crate::app::commands) fn run(
    shell: &mut Shell,
    app: &App,
    agent: &mut Agent<'_>,
    name: &str,
    args: &str,
) -> Option<Result<Step>> {
    let args = args.trim();
    let result = match name {
        "advisor" => advisor(shell, agent, args),
        "external-thinking" => external_thinking(shell, agent, args),
        "anonymize" => anonymize(shell, app, agent, args),
        "benchmark" => benchmark(shell, app, args),
        "weights" if matches!(args.split_whitespace().next(), Some("promote" | "revert")) => {
            return Some(weights_switch(shell, app, agent, args));
        }
        "weights" if args.split_whitespace().next() == Some("improve") => {
            return Some(weights_improve(shell, app, agent, args));
        }
        "weights" if args == "knowledge" => {
            shell.note(
                "Model knowledge",
                crate::weights::knowledge::render(
                    &crate::weights::knowledge::stored_report(&app.config)
                        .unwrap_or_else(|error| serde_json::json!({"error": format!("{error:#}")})),
                ),
            );
            Ok(())
        }
        "weights"
            if args.split_whitespace().next() == Some("analyze")
                && !args.split_whitespace().any(|word| word == "--explainer") =>
        {
            return Some(weights_analyze(shell, app, agent, args));
        }
        "weights" => weights_job(shell, app, args),
        _ => return None,
    };
    Some(result.map(|()| Step::Done))
}

/// The schedule editor, the hook listing, the relay and the `dial` subcommands that run as their
/// own background process. None uses the agent, so they run at once even during a turn.
/// `/benchmark` stays deferred: it drives models and would compete with the turn for compute.
pub(in crate::app::commands) fn run_live(
    shell: &mut Shell,
    app: &App,
    name: &str,
    args: &str,
) -> Option<Result<Step>> {
    let result = match name {
        "watch" => watch(shell, app, args),
        "schedule" => schedule(shell, app, args),
        "gc" => gc(shell, app, args),
        "images" => images(shell, app, args),
        "update" => update(shell, app, args),
        "relay" => relay(shell, app, args),
        "hooks" => hooks(shell, app),
        "weights" if matches!(args, "" | "status" | "open") => weights(shell, app, args),
        _ => return None,
    };
    Some(result.map(|()| Step::Done))
}

fn watch(shell: &mut Shell, app: &App, args: &str) -> Result<()> {
    if !args.trim().is_empty() {
        shell.note("Watch", "Usage: /watch");
        return Ok(());
    }
    crate::cli::watch::enable(&app.layout, &shell.session_id)?;
    let argv = vec![
        std::env::current_exe()?.to_string_lossy().into_owned(),
        "-C".to_owned(),
        app.layout.project_root.to_string_lossy().into_owned(),
        "watch".to_owned(),
        shell.session_id.clone(),
    ];
    let command = watch_launch::display_command(&argv, cfg!(windows))?;
    match watch_launch::target() {
        Ok(Some(launcher)) => {
            // Keep the manual command visible even if the split fails or the job slot is busy.
            shell.note("Watch", watch_launch::opening_message(&launcher, &command));
            spawn_job_streaming(shell, "Watch", move |cancel, _progress| {
                Ok(match watch_launch::launch(&launcher, &argv, &cancel) {
                    Ok(()) => watch_launch::opened_message(&launcher),
                    Err(error) => watch_launch::failed_message(&launcher, &error, &command),
                })
            })
        }
        Ok(None) => shell.note("Watch", watch_launch::unavailable_message(None, &command)),
        Err(error) => shell.note(
            "Watch",
            watch_launch::unavailable_message(Some(&error), &command),
        ),
    }
    Ok(())
}

/// `on`, `off` or a status request; an empty argument is a status request.
fn toggle(args: &str, usage: &str) -> Result<Option<bool>> {
    match args {
        "on" | "enable" => Ok(Some(true)),
        "off" | "disable" => Ok(Some(false)),
        "" | "status" => Ok(None),
        _ => bail!("Usage: {usage}"),
    }
}

fn advisor(shell: &mut Shell, agent: &mut Agent<'_>, args: &str) -> Result<()> {
    const TITLE: &str = "Advisor";
    let wanted = if args == "completion" {
        agent.set_advisor_completion_only();
        None
    } else {
        match toggle(args, "/advisor on|completion|off|status") {
            Ok(wanted) => wanted,
            Err(error) => {
                shell.note(TITLE, error.to_string());
                return Ok(());
            }
        }
    };
    if let Some(on) = wanted {
        agent.set_advisor(on);
    }
    let model = agent.advisor_model();
    let state = match (agent.advisor_enabled(), agent.advisor_completion_only()) {
        (false, _) => "off",
        (true, true) => "on (completion only)",
        (true, false) => "on",
    };
    let scope = if agent.advisor_completion_only() {
        "reviews tool evidence before completion"
    } else {
        "reviews each tool round (notes reach the next request; an unresolved blocker is re-raised once before completion) and reviews tool evidence before completion"
    };
    let text = match (agent.advisor_enabled(), model) {
        (true, Some(model)) => format!(
            "{state}: {model} {scope} and can request one repair pass, then reviews the result. Notes are unverified. Normal approvals and limits apply. Remote coaching requires escalation.allow_remote=true. For this process only."
        ),
        (true, None) => format!(
            "{state}, but no `coach` model role is assigned, so reviews are skipped. Assign one in /models → Roles."
        ),
        (false, Some(model)) => format!(
            "{state}. /advisor on reviews turns with {model}; /advisor completion reviews only before completion."
        ),
        (false, None) => {
            format!("{state}. Assign a `coach` model role in /models → Roles, then /advisor on.")
        }
    };
    shell.note(TITLE, text);
    Ok(())
}

fn external_thinking(shell: &mut Shell, agent: &mut Agent<'_>, args: &str) -> Result<()> {
    const TITLE: &str = "External thinking";
    let wanted = match toggle(args, "/external-thinking on|off|status") {
        Ok(wanted) => wanted,
        Err(error) => {
            shell.note(TITLE, error.to_string());
            return Ok(());
        }
    };
    if let Some(on) = wanted {
        agent.set_external_thinking(on);
    }
    shell.note(
        TITLE,
        if agent.external_thinking_enabled() {
            "on: provider reasoning is turned off and the model reasons in a <scratchpad> that is stripped before replies are shown or stored. Takes effect on the next request; for this process only."
        } else {
            "off: the model's own reasoning settings apply."
        },
    );
    Ok(())
}

fn schedule(shell: &mut Shell, app: &App, args: &str) -> Result<()> {
    use crate::schedule::{self, Store};
    const TITLE: &str = "Schedule";
    const USAGE: &str = "/schedule list\n/schedule add --every 1h|--at 08:00 [--days weekdays]|--watch GLOB [--allow TOOL]... [--yes] [--id NAME] PROMPT\n/schedule remove ID\n/schedule log ID\n/schedule run   (runs due entries once, in the background)";
    let store = Store::new(&app.layout)?;
    let (action, rest) = args
        .split_once(char::is_whitespace)
        .map_or((args, ""), |(action, rest)| (action, rest.trim()));
    match action {
        "" | "list" => {
            let state = store.last_runs()?;
            let entries = store.load()?;
            let text = if entries.is_empty() {
                format!("No schedules yet.\n{USAGE}")
            } else {
                entries
                    .iter()
                    .map(|entry| schedule::describe(entry, state.get(&entry.id).copied()))
                    .chain([scheduler_note(store.running()?).to_owned()])
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            shell.note(TITLE, text);
        }
        "add" => {
            let entry = parse_schedule_add(rest)?;
            if entry.prompt.is_empty()
                || (entry.every_secs.is_none() && entry.watch.is_empty() && entry.at.is_empty())
            {
                shell.note(TITLE, USAGE);
                return Ok(());
            }
            let access = entry.access_description();
            let id = store.add(entry)?;
            shell.note(
                TITLE,
                format!(
                    "Added {id} ({access}). {}",
                    scheduler_note(store.running()?)
                ),
            );
        }
        "remove" if !rest.is_empty() => {
            store.remove(rest)?;
            shell.note(TITLE, format!("Removed {rest}."));
        }
        "log" if !rest.is_empty() => {
            let text = schedule_log(&store, rest)?;
            shell.note(TITLE, text);
        }
        "run" => spawn_dial(
            shell,
            app,
            "Schedule",
            vec!["schedule".into(), "run".into(), "--once".into()],
            None,
        )?,
        _ => shell.note(TITLE, USAGE),
    }
    Ok(())
}

/// Saved schedules run only while a scheduler process does.
fn scheduler_note(running: bool) -> &'static str {
    if running {
        "A scheduler is running for this project, so due schedules run on their own."
    } else {
        "No scheduler is running, so nothing runs on its own. Keep `dial schedule run` open in a terminal, or turn on Routines in Dial Desktop. /schedule run runs what is due once."
    }
}

/// The run log of schedule `id`, or the text saying it has none. As in `dial schedule log`, the id
/// names a file under `schedule-logs/`, so anything but a schedule id is refused before it is
/// joined into a path, and a log that exists but cannot be read is an error, not "no runs".
fn schedule_log(store: &crate::schedule::Store, id: &str) -> Result<String> {
    anyhow::ensure!(
        crate::schedule::Entry::valid_id(id),
        "invalid schedule id {id:?}"
    );
    match std::fs::read_to_string(store.log_path(id)) {
        Ok(text) => Ok(text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            Ok(format!("No runs logged for {id}."))
        }
        Err(error) => Err(error).with_context(|| format!("reading the run log of {id}")),
    }
}

pub(crate) fn parse_schedule_add(args: &str) -> Result<crate::schedule::Entry> {
    let words = shlex::split(args).context("unbalanced quotes in /schedule add")?;
    let mut every = None;
    let mut watch = Vec::new();
    let mut at = Vec::new();
    let mut days = Vec::new();
    let mut allow = Vec::new();
    let mut id = None;
    let mut yes = false;
    let mut prompt = Vec::new();
    let mut words = words.into_iter();
    while let Some(word) = words.next() {
        let mut value = |flag: &str| {
            words
                .next()
                .with_context(|| format!("{flag} needs a value"))
        };
        match word.as_str() {
            "--every" => every = Some(value("--every")?),
            "--watch" => watch.push(value("--watch")?),
            "--at" => at.push(value("--at")?),
            "--days" => days.push(value("--days")?),
            "--allow" => allow.push(value("--allow")?),
            "--id" => id = Some(value("--id")?),
            "--yes" | "-y" => yes = true,
            "--" => {
                prompt.extend(words.by_ref());
                break;
            }
            _ => {
                prompt.push(word);
                prompt.extend(words.by_ref());
            }
        }
    }
    crate::schedule::Entry::new(id, prompt.join(" "), every.as_deref(), watch, allow, yes)?
        .with_times(&at, &days)
}

fn split_args(args: &str) -> Result<Vec<String>> {
    shlex::split(args).context("unbalanced quotes in the arguments")
}

fn gc(shell: &mut Shell, app: &App, args: &str) -> Result<()> {
    let mut argv = vec!["gc".to_owned()];
    for word in split_args(args)? {
        argv.push(if word == "apply" {
            "--apply".into()
        } else {
            word
        });
    }
    spawn_dial(shell, app, "GC", argv, None)
}

fn anonymize(shell: &mut Shell, app: &App, agent: &mut Agent<'_>, args: &str) -> Result<()> {
    let mut words = split_args(args)?;
    if words.first().is_none_or(|word| word.starts_with('-')) {
        // The file path resolves even for sessions the listing skips (no titled user turn yet).
        let current = agent.session().path().map_or_else(
            || agent.session().id().to_owned(),
            |path| path.to_string_lossy().into_owned(),
        );
        words.insert(0, current);
    }
    let mut argv = vec!["anonymize".to_owned()];
    argv.extend(words);
    spawn_dial(shell, app, "Anonymize", argv, None)
}

fn images(shell: &mut Shell, app: &App, args: &str) -> Result<()> {
    let mut argv = vec!["images".to_owned()];
    argv.extend(split_args(args)?);
    spawn_dial(shell, app, "Images", argv, None)
}

fn update(shell: &mut Shell, app: &App, args: &str) -> Result<()> {
    let mut argv = vec!["update".to_owned()];
    let mut words = split_args(args)?;
    // `/update 0.2.8` names a version the way the hint shows; the CLI spells it `--version`.
    if let [version] = words.as_slice()
        && !version.starts_with('-')
    {
        words = vec!["--version".to_owned(), version.clone()];
    }
    // A successful check (or an already-current installation) is not an upgrade.
    let read_only = words
        .iter()
        .any(|arg| matches!(arg.as_str(), "--check" | "--help" | "-h"));
    argv.extend(words);
    let tip =
        (!read_only).then_some("If Dial was updated, run /restart to use it in this session.");
    spawn_dial(shell, app, "Update", argv, tip)
}

fn benchmark(shell: &mut Shell, app: &App, args: &str) -> Result<()> {
    let args = args.trim();
    if matches!(args, "" | "open" | "status" | "stop") {
        let result = crate::benchmark::dashboard::handle(
            &app.layout.project_root,
            if args.is_empty() { "open" } else { args },
        )?;
        if let Some(url) = result["url"].as_str() {
            if args != "status" {
                crate::llm::oauth::util::open_browser(url);
            }
            shell.note("Benchmark", format!("Select agents and task suites, review quota use, then start. Live results and the final comparison image appear here: {url}"));
        } else {
            shell.note("Benchmark", result["status"].as_str().unwrap_or("closed"));
        }
        return Ok(());
    }
    let mut argv = vec!["benchmark".to_owned()];
    argv.extend(split_args(args)?);
    spawn_dial(shell, app, "Benchmark", argv, None)
}

/// `/weights`, `/weights status` and `/weights open`: stored results only, never a model load.
fn weights(shell: &mut Shell, app: &App, args: &str) -> Result<()> {
    if args != "status" {
        let url = crate::weights::dashboard::url(&app.config)?;
        let opened = crate::llm::oauth::util::open_browser(&url);
        shell.note(
            "Weights",
            if opened {
                format!("Dashboard: {url}")
            } else {
                format!("Dashboard: {url} (open it in a browser)")
            },
        );
    }
    if args != "open" {
        let status = crate::weights::status(&app.config);
        shell.note("Weights", crate::weights::render_status(&status));
    }
    Ok(())
}

/// `/weights map|stats|activations|trace|experiment|generate|direction|edit|evaluate ...`:
/// `dial weights` for this session's model as a background job. It joins this session's
/// foreground compute instead of competing with it.
fn weights_job(shell: &mut Shell, app: &App, args: &str) -> Result<()> {
    let words = split_args(args)?;
    let op = words.first().map(String::as_str).unwrap_or_default();
    if !matches!(
        op,
        "experiment"
            | "evaluate"
            | "combine"
            | "history"
            | "show"
            | "compare"
            | "prune"
            | "cases"
            | "next"
            | "knowledge"
    ) {
        crate::weights::Operation::parse(op).context(
            "Usage: /weights [status|open|map|stats|activations|trace|experiment NAME [--budget N]|generate --experiment E --cases FILE|direction NAME --experiment E --positive FILE --negative FILE|edit NAME --experiment E --direction D --layers 10,11|evaluate EDIT --cases FILE|promote EDIT|revert]",
        )?;
    }
    crate::weights::target(&app.config)?;
    // `target` accepted only Dial-owned MLX. Without `weights.model` the main model is that
    // target, so the child is pinned to it: the saved configuration may name a hosted provider
    // and endpoint for other sessions. With `weights.model` the child resolves the same setting.
    let mut argv = Vec::new();
    if app.config.weights.model.is_empty() {
        argv.extend(["--provider", "mlx", "--model", app.config.model.as_str()].map(str::to_owned));
    }
    argv.push("weights".to_owned());
    argv.extend(words);
    spawn_dial(
        shell,
        app,
        "Weights",
        argv,
        Some("Finished. /weights open shows the result in the dashboard."),
    )
}

/// `/weights improve [--with MODEL] GOAL`: hand the user's goal to a model with the weight-editing
/// playbook, so it runs the `model_weights` loop itself. The weights edited are those of the model
/// in force now (or `weights.model`); the model that drives the loop may be another one, chosen
/// with `--with` (`@main` keeps the current one) or from a picker when other chat models are
/// configured. The driver is session-only and is put back when the request ends. Every operation
/// still asks for approval and promotion stays with `/weights promote`.
fn weights_improve(
    shell: &mut Shell,
    app: &App,
    agent: &mut Agent<'_>,
    args: &str,
) -> Result<Step> {
    let rest = args
        .trim()
        .strip_prefix("improve")
        .unwrap_or_default()
        .trim();
    let (driver, goal) = match rest.strip_prefix("--with") {
        Some(rest) => {
            let rest = rest.trim_start();
            let (selector, goal) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
            (Some(selector), goal.trim())
        }
        None => (None, rest),
    };
    if goal.is_empty() || driver == Some("") {
        bail!(
            "Usage: /weights improve [--with MODEL] GOAL, for example /weights improve stop endless repetition in long lists"
        );
    }
    let config = agent.effective_config();
    let target = crate::weights::target(config)?;
    if !config
        .integrations
        .iter()
        .any(|name| name == "model_weights")
    {
        bail!(
            "the model_weights tool is off. Add \"model_weights\" to `integrations` in /settings (Tools), then run this again"
        );
    }
    let prompt = crate::weights::improvement_prompt(goal);
    let driver = match driver {
        Some(selector) => crate::agent::modes::switch::resolve(config, selector)?,
        None => {
            let choices = driver_choices(config, goal);
            if choices.items.len() > 1 {
                return shell.open(
                    app,
                    agent,
                    crate::app::overlay::Which::Choice(Box::new(choices)),
                );
            }
            return shell.run_turn(app, agent, &prompt);
        }
    };
    let current = config.selection();
    if driver.provider == current.provider && driver.model == current.model {
        return shell.run_turn(app, agent, &prompt);
    }
    if !shell.wait_compute(app)? {
        return Ok(Step::Done);
    }
    let prior = agent.drive_weights_with(&driver, &target)?;
    shell.note(
        "Weights",
        format!(
            "{} drives this request; it edits {}. The session model returns afterwards.",
            driver.display_name(),
            target.display()
        ),
    );
    let step = shell.run_turn(app, agent, &prompt);
    if let Err(error) = agent.restore_model_override(prior) {
        shell.note(
            "Weights",
            format!("could not restore the session model: {error:#}"),
        );
    }
    step
}

/// `/weights analyze`: the analysis as a background job, after a picker of the model that writes
/// and rates the part explanations when another chat model is configured. Each row reruns
/// `/weights analyze --explainer MODEL`; with no choice the analyzed model explains itself.
fn weights_analyze(
    shell: &mut Shell,
    app: &App,
    agent: &mut Agent<'_>,
    args: &str,
) -> Result<Step> {
    let explainers = crate::weights::explainer::choices(agent.effective_config());
    if explainers.len() < 2 {
        weights_job(shell, app, &format!("{args} --explainer @self"))?;
        return Ok(Step::Done);
    }
    let rest = args
        .trim()
        .strip_prefix("analyze")
        .unwrap_or_default()
        .trim();
    let items = explainers
        .into_iter()
        .enumerate()
        .map(|(index, choice)| ChoiceItem {
            value: format!("--explainer {} {rest}", choice.value)
                .trim_end()
                .to_owned(),
            label: choice.label,
            detail: choice.detail,
            current: index == 0,
        })
        .collect();
    let choices = ChoiceSpec {
        title: "Weights · choose the model that explains the parts".into(),
        command: "weights".into(),
        verb: "analyze",
        items,
        prompt: "Filter models:".into(),
        summary: "The analyzed model still does every measurement; the chosen model only sees built-in probe text."
            .into(),
        current_tag: Some("analyzed".into()),
        ..Default::default()
    };
    shell.open(
        app,
        agent,
        crate::app::overlay::Which::Choice(Box::new(choices)),
    )
}

/// Roles that never answer chat, so they cannot drive the weight-editing loop.
const NON_CHAT_ROLES: &[&str] = &[
    "embedding",
    "grounding",
    "image",
    "image_embedding",
    "memory",
];

/// The picker for `/weights improve GOAL`: the current model first, then every other configured
/// chat model (roles and favorites). Each row runs `/weights improve --with MODEL GOAL`.
fn driver_choices(config: &crate::config::types::Config, goal: &str) -> ChoiceSpec {
    let current = config.selection();
    let mut seen = std::collections::BTreeSet::new();
    seen.insert(format!("{}/{}", current.provider, current.model));
    let mut items = vec![ChoiceItem {
        value: format!("--with @main {goal}"),
        label: format!("{} (current model)", current.display_name()),
        detail: "The model whose weights are edited also runs the loop.".into(),
        current: true,
    }];
    let roles = config
        .model_roles
        .iter()
        .filter(|(role, _)| !NON_CHAT_ROLES.contains(&role.as_str()))
        .map(|(role, selection)| (format!("role {role}"), selection));
    let favorites = config
        .model_favorites
        .iter()
        .map(|selection| ("favorite".to_owned(), selection));
    for (source, selection) in roles.chain(favorites) {
        let key = format!("{}/{}", selection.provider, selection.model);
        if selection.model.is_empty() || !seen.insert(key.clone()) {
            continue;
        }
        items.push(ChoiceItem {
            value: format!("--with {key} {goal}"),
            label: selection.display_name(),
            detail: format!("{key} · {source}: drives the loop for this request only"),
            current: false,
        });
    }
    ChoiceSpec {
        title: "Weights · choose the model that runs the edit loop".into(),
        command: "weights".into(),
        verb: "improve",
        items,
        prompt: "Filter models:".into(),
        summary: "The edited weights stay those of the current model (or weights.model).".into(),
        current_tag: Some("edited".into()),
        ..Default::default()
    }
}

/// `/weights promote NAME` and `/weights revert`: save this project's main model as the edited
/// copy (only after its evaluation passed) or its base, and adopt it in this session.
fn weights_switch(shell: &mut Shell, app: &App, agent: &mut Agent<'_>, args: &str) -> Result<Step> {
    let words = split_args(args)?;
    let switch = match words.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["promote", name] => crate::weights::promotion(&app.config, name)?,
        ["revert"] => crate::weights::reversion(&app.config)?,
        _ => bail!("Usage: /weights promote EDIT or /weights revert"),
    };
    app.save_settings(
        crate::config::settings_store::Scope::Project,
        &switch.changes,
        switch.role,
    )?;
    let fresh = app.reload()?;
    shell.note("Weights", switch.message);
    Ok(shell.config_changed(app, agent, fresh))
}

/// Run `dial ARGS` from the project directory as a background job (see [`spawn_process`]).
fn spawn_dial(
    shell: &mut Shell,
    app: &App,
    label: &'static str,
    argv: Vec<String>,
    after_success: Option<&'static str>,
) -> Result<()> {
    let exe = std::env::current_exe().context("locating the dial executable")?;
    let shown = format!("dial {}", argv.join(" "));
    let message = after_success.map_or_else(|| "Finished.".to_owned(), str::to_owned);
    spawn_process(
        shell,
        label,
        exe.into_os_string(),
        argv.into_iter().map(OsString::from).collect(),
        app.layout.project_root.clone(),
        shown,
        move || Ok(message),
    );
    Ok(())
}

/// Run `program ARGV` in `cwd` as a background job. Output lines stream into the transcript under
/// `label`, after the `$ shown` command line; the job's cancellation kills the child process.
/// After a successful exit, `finish` produces the job's result message.
pub(in crate::app::commands) fn spawn_process(
    shell: &mut Shell,
    label: &'static str,
    program: OsString,
    argv: Vec<OsString>,
    cwd: PathBuf,
    shown: String,
    finish: impl FnOnce() -> Result<String> + Send + 'static,
) {
    spawn_job_streaming(shell, label, move |cancel: Arc<AtomicBool>, progress| {
        progress(&format!("$ {shown}"));
        let mut child = Command::new(&program)
            .args(&argv)
            .current_dir(&cwd)
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| {
                if error.kind() == std::io::ErrorKind::NotFound {
                    anyhow::anyhow!(
                        "starting {shown}: {} was not found on PATH",
                        program.to_string_lossy()
                    )
                } else {
                    anyhow::Error::new(error).context(format!("starting {shown}"))
                }
            })?;
        let (tx, rx) = mpsc::channel::<String>();
        let readers: Vec<_> = [
            child
                .stdout
                .take()
                .map(|out| Box::new(out) as Box<dyn std::io::Read + Send>),
            child
                .stderr
                .take()
                .map(|err| Box::new(err) as Box<dyn std::io::Read + Send>),
        ]
        .into_iter()
        .flatten()
        .map(|stream| {
            let tx = tx.clone();
            std::thread::spawn(move || {
                for line in BufReader::new(stream).lines().map_while(Result::ok) {
                    if tx.send(line).is_err() {
                        break;
                    }
                }
            })
        })
        .collect();
        drop(tx);
        let status = loop {
            if cancel.load(Ordering::SeqCst) {
                let _ = child.kill();
                let _ = child.wait();
                bail!("cancelled");
            }
            match rx.recv_timeout(std::time::Duration::from_millis(100)) {
                Ok(line) => progress(&line),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break child.wait()?,
            }
            if let Some(status) = child.try_wait()? {
                for line in rx.try_iter() {
                    progress(&line);
                }
                break status;
            }
        };
        for reader in readers {
            let _ = reader.join();
        }
        for line in rx.try_iter() {
            progress(&line);
        }
        if status.success() {
            finish()
        } else {
            bail!("{shown} exited with {status}")
        }
    });
}

/// The relay child started by `/relay start`, kept until `/relay stop` or exit.
static RELAY: Mutex<Option<(Child, String)>> = Mutex::new(None);

fn relay(shell: &mut Shell, app: &App, args: &str) -> Result<()> {
    const TITLE: &str = "Relay";
    let mut slot = RELAY
        .lock()
        .map_err(|_| anyhow::anyhow!("relay state is poisoned"))?;
    // Forget a relay that has exited on its own.
    if let Some((child, _)) = slot.as_mut()
        && child.try_wait()?.is_some()
    {
        *slot = None;
    }
    let (action, rest) = args
        .split_once(char::is_whitespace)
        .map_or((args, ""), |(action, rest)| (action, rest.trim()));
    match action {
        "start" => {
            if let Some((_, bind)) = slot.as_ref() {
                shell.note(TITLE, format!("Already running on {bind}."));
                return Ok(());
            }
            let bind = if rest.is_empty() {
                "127.0.0.1:7331"
            } else {
                rest
            };
            bind.parse::<std::net::SocketAddr>()
                .with_context(|| format!("{bind:?} is not an address like 127.0.0.1:7331"))?;
            let mut child = crate::platform::process::spawn(
                Command::new(std::env::current_exe()?)
                    .args(["relay", "--bind", bind])
                    .current_dir(&app.layout.project_root)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::piped()),
            )
            .context("starting the relay")?;
            if let Err(error) = await_relay_ready(&mut child) {
                let _ = child.kill();
                let _ = child.wait();
                return Err(error);
            }
            *slot = Some((child, bind.to_owned()));
            let configured = &app.config.collab.relay_url;
            shell.note(
                TITLE,
                format!(
                    "Listening on {bind}. /collab uses {configured}; set collab.relay_url to ws://{bind} in /settings to host through it. Stops with /relay stop or when dial exits."
                ),
            );
        }
        "stop" => match slot.take() {
            Some((mut child, bind)) => {
                let _ = child.kill();
                let _ = child.wait();
                shell.note(TITLE, format!("Stopped the relay on {bind}."));
            }
            None => shell.note(TITLE, "No relay started from this session."),
        },
        "" | "status" => shell.note(
            TITLE,
            match slot.as_ref() {
                Some((_, bind)) => format!("Running on {bind}."),
                None => "Not running. /relay start [ADDR] starts one (default 127.0.0.1:7331)."
                    .to_owned(),
            },
        ),
        _ => shell.note(TITLE, "Usage: /relay start [ADDR] | stop | status"),
    }
    Ok(())
}

/// Stops a relay started with `/relay start`; called when the TUI exits.
pub(crate) fn stop_relay() {
    if let Ok(mut slot) = RELAY.lock()
        && let Some((mut child, _)) = slot.take()
    {
        let _ = child.kill();
        let _ = child.wait();
    }
}

/// Readiness comes from the child after bind, not a racy probe of a possibly unrelated listener.
fn await_relay_ready(child: &mut Child) -> Result<()> {
    let stderr = child
        .stderr
        .take()
        .context("relay readiness pipe is missing")?;
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("dial-relay-ready".into())
        .spawn(move || {
            use std::io::{BufRead, BufReader};
            let mut announced = false;
            let mut diagnostic = String::new();
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                if !announced && line.starts_with("Dial collaboration relay listening on ") {
                    announced = true;
                    let _ = tx.send(Ok(()));
                } else if !announced && diagnostic.len() < 4096 {
                    diagnostic.push_str(&line);
                    diagnostic.push('\n');
                }
            }
            if !announced {
                let _ = tx.send(Err(diagnostic));
            }
        })
        .context("starting relay readiness reader")?;
    match rx.recv_timeout(std::time::Duration::from_secs(5)) {
        Ok(Ok(())) => Ok(()),
        Ok(Err(message)) => bail!("relay failed before listening: {}", message.trim()),
        Err(error) => bail!("relay did not confirm readiness: {error}"),
    }
}

fn hooks(shell: &mut Shell, app: &App) -> Result<()> {
    shell.note(
        "Hooks",
        hook_lines(&app.config, &app.layout, &app.overlay).join("\n"),
    );
    Ok(())
}

/// One line per configured hook, in `config.hooks` order, ending with where it is defined; a
/// single explanatory line when there are none. `launch` holds this launch's own settings.
pub(in crate::app::commands) fn hook_lines(
    config: &crate::config::Config,
    layout: &crate::config::paths::Layout,
    launch: &toml::Table,
) -> Vec<String> {
    if config.hooks.is_empty() {
        return vec!["No lifecycle hooks are configured. Add `[[hooks]]` entries (event, matcher, command) in the user config; see README → Hooks.".to_owned()];
    }
    let sources = HookSources::load(layout, launch);
    config
        .hooks
        .iter()
        .map(|hook| {
            crate::ui::text::one_line(&format!(
                "{}{}: {} (timeout {}, {}) · {}",
                hook.event,
                hook.matcher
                    .as_deref()
                    .map(|m| format!(" [{m}]"))
                    .unwrap_or_default(),
                hook.command.join(" "),
                if hook.timeout_secs == 0 {
                    "none".to_owned()
                } else {
                    format!("{}s", hook.timeout_secs)
                },
                if crate::agent::safety::hooks::fail_closed(hook) {
                    "fails closed"
                } else {
                    "fails open"
                },
                sources.describe(hook)
            ))
        })
        .collect()
}

/// The hooks each configuration layer defines now. Merging drops this, so it is read again.
struct HookSources {
    layers: Vec<(String, Vec<crate::config::types::HookConfig>)>,
    unreadable: Vec<String>,
}

impl HookSources {
    fn load(layout: &crate::config::paths::Layout, launch: &toml::Table) -> Self {
        use crate::config::settings_store::{Scope, load_layer};
        let [global, project] = layout.config_files();
        let mut sources = Self {
            layers: Vec::new(),
            unreadable: Vec::new(),
        };
        for (scope, path) in [(Scope::Global, global), (Scope::Project, project)] {
            let path = path.display().to_string();
            match load_layer(layout, scope) {
                Ok(table) => sources.layers.push((path, defined_hooks(&table))),
                Err(_) => sources.unreadable.push(path),
            }
        }
        sources
            .layers
            .push(("this launch's options".to_owned(), defined_hooks(launch)));
        sources
    }

    /// Identical hooks in several layers are merged into one, so every candidate is named.
    fn describe(&self, hook: &crate::config::types::HookConfig) -> String {
        let found: Vec<&str> = self
            .layers
            .iter()
            .filter(|(_, hooks)| hooks.contains(hook))
            .map(|(name, _)| name.as_str())
            .collect();
        let mut text = match found.as_slice() {
            [] => "source unknown: no current config file defines it".to_owned(),
            [one] => format!("defined in {one}"),
            several => format!("defined in more than one place: {}", several.join(", ")),
        };
        if !self.unreadable.is_empty() {
            text.push_str(&format!(" (could not read {})", self.unreadable.join(", ")));
        }
        text
    }
}

fn defined_hooks(table: &toml::Table) -> Vec<crate::config::types::HookConfig> {
    table
        .get("hooks")
        .and_then(toml::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|hook| hook.clone().try_into().ok())
        .collect()
}

#[cfg(test)]
mod schedule_tests;

#[cfg(test)]
mod tests;
