//! `/handoff [focus]`: summarize the session into a handoff document and compact in place.
//! Previews and runs the `Handoff` compaction method as `/compact handoff` does.

use crate::agent::Agent;
use crate::app::{App, Shell, Step};
use crate::config::compaction::{CompactionMethod, CompactionOptions};
use anyhow::Result;

pub(super) fn run(shell: &mut Shell, app: &App, agent: &mut Agent<'_>, args: &str) -> Result<Step> {
    let focus = args.trim();
    let options = CompactionOptions {
        method: Some(CompactionMethod::Handoff),
        instructions: (!focus.is_empty()).then(|| focus.to_owned()),
        require_method: true,
        ..CompactionOptions::default()
    };
    shell.compact_with_review(app, agent, options)
}
