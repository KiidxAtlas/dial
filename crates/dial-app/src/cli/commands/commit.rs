//! `dial commit`: generate and create a commit for the working tree without the TUI.
//! Changes are committed without confirmation.

use std::path::Path;

use anyhow::Result;

use crate::commit::CommitCommandArgs;
use crate::commit::backend::ProviderBackend;
use crate::commit::run::run_commit_command;
use crate::config::types::Config;

/// The same options as `/commit`; the model comes from the global `-m`.
#[derive(Debug, Clone, clap::Args)]
pub struct CommitArgs {
    /// Push after committing.
    #[arg(long)]
    pub push: bool,
    /// Print the message without committing.
    #[arg(long)]
    pub dry_run: bool,
    /// Leave the changelog alone.
    #[arg(long)]
    pub no_changelog: bool,
    /// Print the outcome as JSON.
    #[arg(long)]
    pub json: bool,
    /// Extra guidance for the message.
    #[arg(short, long, value_name = "TEXT")]
    pub context: Option<String>,
}

/// Runs `dial commit` and returns the process exit code.
pub fn run(config: &Config, cwd: &Path, args: &CommitArgs, model: Option<&str>) -> Result<i32> {
    let request = CommitCommandArgs {
        push: args.push,
        dry_run: args.dry_run,
        no_changelog: args.no_changelog,
        json: args.json,
        context: args.context.clone(),
        model: model.map(str::to_owned),
    };
    let outcome = run_commit_command(&request, cwd, config, &ProviderBackend, &mut |_: &str| true)?;
    if args.json {
        println!("{}", outcome.to_json());
    } else {
        println!("{}", outcome.summary());
    }
    Ok(0)
}
