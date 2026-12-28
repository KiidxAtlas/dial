//! Dependency and memory setup diagnostics.
use crate::args::Cli;
use crate::overlay::overlay;
use anyhow::{Result, bail};
use dial::cli::out::{self, Column, Fit, Role, Style};
use dial::config::{paths::Layout, types::Config};

pub(crate) fn run(
    cli: &Cli,
    layout: &Layout,
    fix: &Option<String>,
    yes: bool,
    all: bool,
    json: bool,
) -> Result<()> {
    let env = dial::setup::deps::Env::for_layout(layout);
    match fix {
        None => {
            let config = overlay(cli).and_then(|overlay| Config::load(layout, Some(overlay)));
            if json {
                let memory = match &config {
                    Ok(config) => dial::setup::memory::doctor_text(config),
                    Err(error) => format!("Memory: settings could not be read ({error:#})."),
                };
                return out::json(&doctor_json(
                    &env,
                    all,
                    &memory,
                    &debuggers(&config, layout),
                ));
            }
            let rows = dial::setup::deps::report(&env);
            let mut page = report(&Style::stdout(), &config, &rows, all);
            page.push_str(&debugger_lines(&debuggers(&config, layout)));
            out::page(&page);
            out::hint(if all {
                "\nPreview a setup with `dial doctor --fix <id>`"
            } else {
                "\nEvery capability: `dial doctor --all`"
            });
        }
        Some(id) if id.starts_with("desktop-voice-") => {
            let target = id.trim_start_matches("desktop-voice-");
            let (kind, choice) = target
                .split_once(':')
                .map_or((target, None), |(kind, choice)| (kind, Some(choice)));
            anyhow::ensure!(
                yes == choice.is_some(),
                "Voice setup requires an explicit confirmed choice"
            );
            match dial::setup::voice::desktop_setup(layout, kind, choice, &mut |line| {
                eprintln!("{line}")
            }) {
                Ok(result) => println!("{result}"),
                Err(error)
                    if choice.is_some_and(|id| id == "piper" || id.starts_with("piper:")) =>
                {
                    // Keep the same Desktop JSON protocol on failure, and the CLI's exit status.
                    println!(
                        "{}",
                        serde_json::json!({"ready": false, "options": [], "error": error.to_string()})
                    );
                    return Err(error);
                }
                Err(error) => return Err(error),
            }
        }
        Some(id) if id == "muse-glimmer" => {
            println!("{}", dial::setup::muse_glimmer(yes)?);
        }
        Some(id) if id.starts_with("embeddings") => {
            let model = dial::setup::embeddings::model_from_id(id)
                .ok_or_else(|| anyhow::anyhow!("unknown embedding model in {id}"))?;
            if yes {
                let cancel = dial::platform::interrupt::install_sigint();
                let summary =
                    dial::setup::embeddings::setup(layout, model, &cancel, &mut |line| {
                        println!("{line}")
                    })?;
                println!("{summary}");
            } else {
                println!(
                    "{}\n\nSet it up with: dial doctor --fix {id} --yes",
                    dial::setup::embeddings::preview_text(model, &layout.user_dir)
                );
            }
        }
        Some(id) => {
            let Some(recipe) = dial::setup::deps::recipe(id) else {
                bail!(
                    "Unknown capability `{id}`. Run `dial doctor --all` to list them with their ids."
                );
            };
            if !yes {
                println!("{}", dial::setup::deps::run::preview_text(id, &env));
                if !dial::setup::deps::is_ready(recipe, &env) {
                    println!("\nSet it up with: dial doctor --fix {id} --yes");
                }
                return Ok(());
            }
            println!("Preparing setup for {id}…");
            let cancel = dial::platform::interrupt::install_sigint();
            let done = dial::setup::deps::run::install_and_save(layout, id, &cancel, &mut |line| {
                println!("{line}")
            })
            .map_err(|error| {
                error.context(format!(
                    "Review with `dial doctor --fix {id}` before retrying"
                ))
            })?;
            println!("Set up and saved:\n{}", done.join("\n"));
        }
    }
    Ok(())
}

/// Save (`Some`) or clear (`None`) the existing executable to use for the capability `id`.
pub(crate) fn choose_executable(
    layout: &Layout,
    id: &str,
    program: Option<&std::path::Path>,
) -> Result<()> {
    let env = dial::setup::deps::Env::for_layout(layout);
    // The choice applies in every project, so a path typed relative to this folder is resolved now.
    let program = program.map(std::path::absolute).transpose()?;
    println!(
        "{}",
        dial::setup::deps::run::choose_executable(&env, id, program.as_deref())?
    );
    Ok(())
}

/// Problems first, then memory and a count of what is installed; `all` lists every capability.
fn report(
    style: &Style,
    config: &Result<Config>,
    rows: &[dial::setup::deps::Row],
    all: bool,
) -> String {
    use dial::setup::{deps::Status, memory};
    let mut problems = Vec::new();
    let mut optional = Vec::new();
    let mut backend = "Off: nothing is remembered between sessions".to_owned();
    match config {
        Err(error) => {
            backend = "Unknown: settings could not be read".to_owned();
            problems.push(format!("Settings could not be read: {error:#}"));
        }
        Ok(config) => {
            if let Some(id) = memory::selected(config) {
                backend = memory::backend_label(id).to_owned();
                let (blocking, rest) = memory::backend_missing(config, id);
                problems.extend(
                    blocking
                        .iter()
                        .map(|step| format!("Memory: {}", shell_steps(step))),
                );
                optional.extend(rest.iter().map(|step| shell_steps(step)));
            }
        }
    }
    let mut out = String::new();
    if problems.is_empty() {
        out.push_str(&style.paint(Role::Good, "No problems found"));
        out.push('\n');
    } else {
        out.push_str(&style.paint(Role::Bad, "Needs attention"));
        out.push('\n');
        for problem in &problems {
            out.push_str(&format!("  {problem}\n"));
        }
    }
    let (ready, missing): (Vec<_>, Vec<_>) = rows
        .iter()
        .partition(|row| matches!(row.status, Status::Ready));
    let label = |name: &str| style.paint(Role::Muted, &format!("{name:<12}"));
    out.push_str(&format!("\n{}  {backend}\n", label("Memory")));
    for step in optional {
        out.push_str(&format!("{}  Optional: {step}\n", " ".repeat(12)));
    }
    out.push_str(&format!(
        "{}  {} installed · {} optional not installed\n",
        label("Capabilities"),
        ready.len(),
        missing.len()
    ));
    if all {
        const READY: [Column; 2] = [
            Column::new("INSTALLED"),
            Column::new("PATH").role(Role::Muted).fit(Fit::End(20)),
        ];
        const MISSING: [Column; 2] = [
            Column::new("NOT INSTALLED").fit(Fit::Start(16)),
            Column::new("ID").role(Role::Accent),
        ];
        let ready: Vec<[String; 2]> = ready
            .iter()
            .map(|row| [row.title.to_owned(), row.detail.clone()])
            .collect();
        let missing: Vec<[String; 2]> = missing
            .iter()
            .map(|row| [row.title.to_owned(), row.id.to_string()])
            .collect();
        for table in [
            (!missing.is_empty()).then(|| out::table(style, &MISSING, &missing)),
            (!ready.is_empty()).then(|| out::table(style, &READY, &ready)),
        ]
        .into_iter()
        .flatten()
        {
            out.push('\n');
            out.push_str(&table);
        }
    }
    out
}

/// Setup steps are worded for the chat; in the shell, name the command that works here.
fn shell_steps(step: &str) -> String {
    step.replace("/setup embeddings", "`dial doctor --fix embeddings`")
        .replace("/roles", "/roles in chat")
        .replace("/settings → Memory", "/settings → Memory in chat")
}

/// The redacted report `/debug report` and Desktop's Copy diagnostics give, for a shell.
pub(crate) fn bug_report(cli: &Cli, layout: &Layout, json: bool) -> Result<()> {
    let config = overlay(cli).and_then(|overlay| Config::load(layout, Some(overlay)));
    let text = dial::support_report::text(layout, &config);
    if json {
        return out::json(&serde_json::json!({"text": text}));
    }
    println!("{text}");
    Ok(())
}

/// Debugger status for this project; unreadable settings fall back to the built-in adapters.
fn debuggers(
    config: &Result<Config>,
    layout: &Layout,
) -> Vec<dial::tools::code::dap::ProjectDebugger> {
    let none = std::collections::BTreeMap::new();
    let configured = config.as_ref().map_or(&none, |config| &config.dap);
    dial::tools::code::dap::project_debuggers(configured, &layout.project_root)
}

/// One line per language in this project, with the fix when no debugger is installed.
fn debugger_lines(rows: &[dial::tools::code::dap::ProjectDebugger]) -> String {
    if rows.is_empty() {
        return String::new();
    }
    let mut out = "\nDebuggers for this project\n".to_owned();
    for row in rows {
        let state = if row.installed {
            "Ready".to_owned()
        } else {
            format!("Not set up. {}", row.fix)
        };
        out.push_str(&format!(
            "  {} ({}): {state}\n",
            row.adapter,
            row.file_types.join(" ")
        ));
    }
    out
}

pub(crate) fn doctor_json(
    env: &dial::setup::deps::Env,
    all: bool,
    memory_note: &str,
    debuggers: &[dial::tools::code::dap::ProjectDebugger],
) -> serde_json::Value {
    use dial::setup::deps::Status;
    let rows = dial::setup::deps::report(env);
    let mut capabilities = Vec::new();
    let mut missing = 0usize;
    for row in rows {
        if !matches!(row.status, Status::Ready) {
            missing += 1;
            if !all {
                continue;
            }
        }
        capabilities.push(dial::setup::deps::plan::capability_json(&row, env));
    }
    let mut notes: Vec<String> = Vec::new();
    if !all && missing > 0 {
        notes.push(format!(
            "Not installed: {missing} optional capabilit{}; `dial doctor --all` lists them with their setup commands.",
            if missing == 1 { "y" } else { "ies" }
        ));
    }
    notes.extend(
        memory_note
            .lines()
            .map(|line| line.trim_end().to_owned())
            .filter(|line| !line.is_empty()),
    );
    serde_json::json!({
        "capabilities": capabilities,
        "notes": notes,
        "debuggers": debuggers,
    })
}

#[cfg(test)]
mod tests;
