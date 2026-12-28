//! `/loop`: repeat a prompt after each turn, bounded by a count or duration and optionally gated by
//! a `--while` / `--until` shell condition. Engine: `agent::modes::loop_runner`.

use crate::agent::Agent;
use crate::agent::modes::loop_runner;
use crate::app::{App, Shell, Step};
use anyhow::Result;
use std::time::Instant;

pub(super) fn run(shell: &mut Shell, app: &App, agent: &mut Agent<'_>, args: &str) -> Result<Step> {
    // Bare `/loop` toggles. New arguments replace a running loop instead of being dropped.
    let toggles_off = args.trim().is_empty() && shell.loop_mode.is_enabled();
    if control(shell, if toggles_off { "stop" } else { args }) {
        return Ok(Step::Done);
    }
    let parsed = match loop_runner::parse_args(args) {
        Ok(parsed) => parsed,
        Err(message) => {
            shell.note("Loop", message);
            return Ok(Step::Done);
        }
    };
    let message = shell.loop_mode.enable(&parsed, Instant::now());
    shell.note("Loop", message);
    match parsed.prompt {
        Some(prompt) => shell.run_turn(app, agent, &prompt),
        None => Ok(Step::Done),
    }
}

/// `/loop status` and `/loop stop` need only the shell, so they also work while a turn runs.
/// Returns false for any other arguments.
pub(in crate::app) fn control(shell: &mut Shell, args: &str) -> bool {
    let text = match args.trim() {
        "status" => shell.loop_mode.status(Instant::now()),
        "stop" | "off" if shell.loop_mode.disable() => {
            "Loop stopped. A turn already running continues; nothing repeats after it.".into()
        }
        "stop" | "off" => "Loop is already off.".into(),
        _ => return false,
    };
    shell.note("Loop", text);
    true
}
