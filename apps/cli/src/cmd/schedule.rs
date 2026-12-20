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
        ScheduleCommand::List => {
            let state = store.last_runs()?;
            let entries = store.load()?;
            if entries.is_empty() {
                println!("no schedules; add one with `dial schedule add`");
            }
            for entry in &entries {
                println!(
                    "{}",
                    schedule::describe(entry, state.get(&entry.id).copied())
                );
            }
        }
        ScheduleCommand::Remove { id } => {
            store.remove(id)?;
            println!("removed {id}");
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
