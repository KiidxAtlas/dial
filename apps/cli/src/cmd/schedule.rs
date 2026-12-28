//! Scheduled task commands.
use crate::args::{Cli, ScheduleCommand};
use crate::overlay::{cli_approval, overlay, requested_approval};
use anyhow::{Result, bail, ensure};
use dial::config::{paths::Layout, types::Config};

pub(crate) fn run(cli: &Cli, layout: &Layout, action: &ScheduleCommand) -> Result<()> {
    use dial::schedule::{self, Entry, Store};
    let store = Store::new(layout)?;
    match action {
        ScheduleCommand::Add {
            prompt,
            every,
            watch,
            at,
            days,
            allow,
            id,
        } => {
            let entry = Entry::new(
                id.clone(),
                prompt.clone(),
                every.as_deref(),
                watch.clone(),
                allow.clone(),
                approve_all(cli)?,
            )?
            .with_times(at, days)?;
            println!("added schedule {}", store.add(entry)?);
        }
        ScheduleCommand::List { json } => list(&store.load()?, &store.last_runs()?, *json)?,
        ScheduleCommand::Remove { id, dry_run } => {
            let entry = store.load()?.into_iter().find(|entry| entry.id == *id);
            // The prompt is shown because a removed schedule can only be added again by hand.
            let what = entry.map(|entry| {
                format!(
                    "{id} ({}): {}",
                    schedule::trigger_text(&entry),
                    entry.prompt.lines().next().unwrap_or_default()
                )
            });
            match what {
                Some(what) if *dry_run => println!("Would remove {what}"),
                what => {
                    store.remove(id)?;
                    println!("Removed {}", what.unwrap_or_else(|| id.clone()));
                }
            }
        }
        ScheduleCommand::Log { id } => {
            ensure!(Entry::valid_id(id), "invalid schedule id {id:?}");
            match std::fs::read_to_string(store.log_path(id)) {
                Ok(text) => print!("{text}"),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    println!("no runs logged for {id}")
                }
                Err(error) => return Err(error.into()),
            }
        }
        ScheduleCommand::Run {
            once,
            readonly_review,
        } => {
            let config = Config::load(layout, Some(overlay(cli)?))?;
            let stop = dial::platform::interrupt::install_sigint();
            let mode = match readonly_review.as_deref() {
                Some(receipt) => schedule::RunMode::ReviewedReadOnly(receipt),
                None if *once => schedule::RunMode::Once,
                None => schedule::RunMode::Continuous,
            };
            schedule::run(layout, mode, config.worker_timeout_secs, &stop)?;
        }
    }
    Ok(())
}

fn list(
    entries: &[dial::schedule::Entry],
    last_runs: &std::collections::HashMap<String, u64>,
    json: bool,
) -> Result<()> {
    use dial::cli::out::{self, Column, Fit, Role, Style};
    if json {
        let rows: Vec<_> = entries
            .iter()
            .map(|entry| serde_json::json!({"schedule": entry, "last_run": last_runs.get(&entry.id)}))
            .collect();
        return out::json(&serde_json::json!({ "schedules": rows }));
    }
    if entries.is_empty() {
        out::hint("No schedules. Add one with `dial schedule add \"<prompt>\" --every 1d`");
        return Ok(());
    }
    const COLUMNS: [Column; 5] = [
        Column::new("ID").role(Role::Accent),
        Column::new("RUNS").fit(Fit::Start(10)),
        Column::new("ACCESS").fit(Fit::Start(9)).drop_at(2),
        Column::new("LAST RUN").drop_at(1),
        Column::new("PROMPT").fit(Fit::Start(16)),
    ];
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |time| time.as_secs());
    let rows: Vec<[String; 5]> = entries
        .iter()
        .map(|entry| {
            let last = last_runs.get(&entry.id).map_or("never".to_owned(), |at| {
                format!(
                    "{} ago",
                    dial::stats::duration_text(now.saturating_sub(*at) * 1000)
                )
            });
            [
                entry.id.clone(),
                dial::schedule::trigger_text(entry),
                entry.access_description(),
                if entry.paused {
                    "paused".to_owned()
                } else {
                    last
                },
                dial::ui::text::one_line(&entry.prompt),
            ]
        })
        .collect();
    print!("{}", out::table(&Style::stdout(), &COLUMNS, &rows));
    Ok(())
}

/// Whether the schedule approves every tool call. A scheduled run has nobody to answer approval
/// prompts, so an entry is either read-only (plus its `--allow` list) or fully approved: `auto`
/// is stored as requested, `readonly` is the default, and any other policy is refused rather than
/// saved as a read-only schedule that could never do the work.
fn approve_all(cli: &Cli) -> Result<bool> {
    // Refuses `--yes` next to a conflicting explicit policy before anything is saved.
    cli_approval(cli)?;
    let Some(requested) = requested_approval(cli)? else {
        return Ok(cli.yes);
    };
    match requested.policy.as_str() {
        "auto" => Ok(true),
        "readonly" => Ok(false),
        _ => bail!(
            "scheduled runs are unattended and do not support {} {}; they are read-only by default. Approve named tools with --allow, or every tool call with --yes (--approval auto)",
            requested.flag,
            requested.typed
        ),
    }
}

#[cfg(test)]
mod tests;
