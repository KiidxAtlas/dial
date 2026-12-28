//! Steering vector management commands.
use crate::args::{Cli, SteeringCommand};
use crate::overlay::overlay;
use anyhow::Result;
use dial::config::{paths::Layout, types::Config};

pub(crate) fn run(cli: &Cli, layout: &Layout, action: &SteeringCommand) -> Result<()> {
    let config = Config::load(layout, Some(overlay(cli)?))?;
    match action {
        SteeringCommand::Status { json } => {
            let value = dial::steering::status(&config);
            if *json {
                dial::cli::out::json(&value)?;
            } else {
                println!("{}", dial::steering::render(&value));
            }
        }
        SteeringCommand::Extract {
            pairs,
            layer,
            adapter,
        } => println!(
            "{}",
            dial::steering::run(&config, "extract", pairs, Some(*layer), adapter.as_deref())?
        ),
        SteeringCommand::Evaluate {
            cases,
            adapter,
            pending,
        } => {
            let path = match pending {
                Some(name) => dial::steering::pending_path(&config, name)?,
                None => dial::llm::steering::vector_path(&config),
            };
            println!(
                "{}",
                dial::steering::run_at(
                    &config,
                    "evaluate",
                    cases,
                    None,
                    adapter.as_deref(),
                    &path
                )?
            )
        }
        SteeringCommand::Export { out } => {
            dial::cli::out::json(&dial::pack::export_steering(&config, out)?)?
        }
        SteeringCommand::Import { pack, replace } => {
            dial::cli::out::json(&dial::pack::import_steering(&config, pack, *replace)?)?
        }
        SteeringCommand::Promote { name, replace } => {
            dial::cli::out::json(&dial::steering::promote(&config, name, *replace)?)?
        }
    }
    Ok(())
}
