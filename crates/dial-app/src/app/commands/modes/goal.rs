//! `/goal`: the private terminal's notes and turn handoff.

use crate::agent::Agent;
use crate::agent::modes::goal::{Edit, EditRefusal};
use crate::app::command_registry::goal::{self, Command};
use crate::app::{App, Shell, Step};
use anyhow::Result;

const USAGE: &str =
    "Usage: /goal [set <objective>|<objective>|show|pause|resume|drop|budget <tokens|off>|guided <idea>|contract <task>]";

pub(super) fn run(shell: &mut Shell, app: &App, agent: &mut Agent<'_>, args: &str) -> Result<Step> {
    match goal::parse(args.trim()) {
        Ok(command) => execute(shell, app, agent, command),
        Err(error) => {
            shell.note("Goal", error.message(USAGE));
            Ok(Step::Done)
        }
    }
}

fn execute(
    shell: &mut Shell,
    app: &App,
    agent: &mut Agent<'_>,
    command: Command<'_>,
) -> Result<Step> {
    let edit = match command {
        Command::Show => {
            shell.note("Goal", agent.modes().goal.describe());
            return Ok(Step::Done);
        }
        Command::Edit(edit) => edit,
        Command::Budget { tokens, .. } => Edit::Budget(tokens),
        Command::Contract(task) => {
            return shell.run_turn(app, agent, &super::contract_kickoff(task));
        }
    };
    let prepared = match edit.prepare(&agent.modes().goal) {
        Ok(prepared) => prepared,
        Err(error) => {
            let (title, note) = match error {
                EditRefusal::ExistingGoal => (
                    "Guided goal",
                    "A goal already exists; `/goal drop` it first.",
                ),
                EditRefusal::NoBudgetGoal => ("Goal", "No active goal."),
                EditRefusal::CompletedBudgetGoal => ("Goal", "Goal is already complete."),
                EditRefusal::State(error) => ("Goal", error),
            };
            shell.note(title, note);
            return Ok(Step::Done);
        }
    };
    let prompt = agent.commit_goal_edit(prepared)?;
    match edit {
        Edit::Set { objective, .. } => shell.note("Goal", format!("Goal set: {objective}")),
        Edit::Pause => shell.note("Goal", "Goal paused."),
        Edit::Resume => shell.note("Goal", "Goal resumed."),
        Edit::Drop => shell.note("Goal", "Goal dropped."),
        Edit::Budget(Some(tokens)) => shell.note("Goal", format!("Goal budget set to {tokens}.")),
        Edit::Budget(None) => shell.note("Goal", "Goal budget cleared."),
        Edit::Guided(_) => {}
    }
    match (prompt, command) {
        // Unlike RPC, the private shell records the user's original budget spelling.
        (Some(_), Command::Budget { raw, .. }) => {
            shell.run_turn(app, agent, &format!("/goal budget {raw}"))
        }
        (Some(text), _) => shell.run_turn(app, agent, &text),
        (None, _) => Ok(Step::Done),
    }
}
