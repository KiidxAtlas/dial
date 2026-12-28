//! `/shake [elide]`: elide archived tool results from context.
//! Previews and runs the `Shake` method (archived tool results become artifact references) as
//! `/compact shake` does.

use crate::agent::Agent;
use crate::app::{App, Shell, Step};
use crate::config::compaction::{CompactionMethod, CompactionOptions};
use anyhow::{Result, bail};

pub(super) fn run(shell: &mut Shell, app: &App, agent: &mut Agent<'_>, args: &str) -> Result<Step> {
    let mode = args.trim();
    let mode = if mode.is_empty() { "elide" } else { mode };
    match mode {
        "elide" => {
            let options = CompactionOptions {
                method: Some(CompactionMethod::Shake),
                require_method: true,
                ..CompactionOptions::default()
            };
            shell.compact_with_review(app, agent, options)
        }
        "images" | "thinking" => bail!(
            "/shake {mode} is not supported: Dial's shake engine only elides archived tool results (use /shake or /shake elide)"
        ),
        other => bail!("unknown shake mode `{other}`; use /shake or /shake elide"),
    }
}
