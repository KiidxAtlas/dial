//! Calls that steer the turn itself: the plan, a question to the user, and the final outcome.
use super::*;

impl Agent<'_> {
    pub(super) fn todo_tool(&mut self, args: &Value, ui: &mut dyn Ui) -> ToolOutput {
        if let Some(legacy) = crate::agent::workflow::todo::state_call(args) {
            let contract = crate::agent::workflow::evidence::working_schema();
            if let Err(error) =
                crate::tools::surface::catalog::validate_arguments(&contract, &legacy)
            {
                return ToolOutput::err(format!(
                    "todo {}: {error}\nState contract: {}",
                    args["op"].as_str().unwrap_or_default(),
                    contract["function"]["description"]
                        .as_str()
                        .unwrap_or_default()
                ));
            }
            return self.working_state_tool(&legacy, ui);
        }
        let mut state = self.session.control_state();
        let mut next = self.todo.clone();
        let output =
            next.call_for_instruction(args, state["current_instruction_entry_id"].as_str());
        if output.is_error || next == self.todo {
            return output;
        }
        next.save_to_control(&mut state);
        if let Err(error) = self.session.set_control_state(state) {
            return refused(&format!("could not persist todos: {error:#}"));
        }
        self.todo = next;
        ui.todo(&self.todo);
        output
    }

    pub(super) fn ask_tool(&mut self, args: &Value, ui: &mut dyn Ui) -> ToolOutput {
        let request = match crate::agent::workflow::questions::prepare(
            args,
            self.config,
            self.plan_mode,
            self.session.id(),
        ) {
            Ok(request) => request,
            Err(error) => return ToolOutput::err(error),
        };
        match self.completion_decision(
            TurnOutcome::NeedsInput,
            crate::agent::outcome::completion::ReplyChannel::Explicit,
            ui,
        ) {
            crate::agent::outcome::completion::Decision::Continue(note)
            | crate::agent::outcome::completion::Decision::Incomplete(note) => {
                return ToolOutput::err(note);
            }
            crate::agent::outcome::completion::Decision::Accept(_) => {}
        }
        self.step_checks.permission_prompt_closed = true;
        let outcome = ui.ask_questions(&request, self.interrupt.as_ref());
        crate::agent::workflow::questions::output(&request, outcome, self.interrupt.as_ref())
    }

    pub(super) fn finish_tool(&mut self, args: &Value, ui: &mut dyn Ui) -> ToolOutput {
        let finish = match crate::agent::outcome::completion::Finish::parse(args) {
            Ok(finish) => finish,
            Err(error) => return refused(&error),
        };
        if finish.outcome == TurnOutcome::Completed && !self.hermetic {
            match self.wait_for_background_event(ui) {
                Ok(true) => {
                    return ToolOutput::ok("Completion deferred: running work produced an event, new input arrived, or a stop boundary was reached. Incorporate worker findings and current user direction; fetch background job output or its artifact if only a terminal notice was delivered. Waiting does not establish success.".into())
                        .with_effects(crate::tools::surface::outcome::Effects::None);
                }
                Ok(false) => {}
                Err(error) => {
                    return ToolOutput::err(format!("waiting for running work: {error:#}"))
                        .with_effects(crate::tools::surface::outcome::Effects::None);
                }
            }
        }

        if finish.outcome == TurnOutcome::Blocked
            && let Some(note) = self.permission_reminder(&finish.text, ui)
        {
            return ToolOutput::ok(note)
                .with_effects(crate::tools::surface::outcome::Effects::None);
        }
        match self.completion_decision(
            finish.outcome,
            crate::agent::outcome::completion::ReplyChannel::Explicit,
            ui,
        ) {
            crate::agent::outcome::completion::Decision::Continue(note) => {
                return ToolOutput::ok(note)
                    .with_effects(crate::tools::surface::outcome::Effects::None);
            }
            crate::agent::outcome::completion::Decision::Incomplete(reason) => {
                self.step_checks.finish_accepted = true;
                return ToolOutput::structured(json!({
                    "accepted_outcome": "incomplete", "candidate_summary":finish.summary,
                    "reason":reason,
                }));
            }
            crate::agent::outcome::completion::Decision::Accept(_) => {}
        }
        if finish.outcome == TurnOutcome::NeedsInput {
            self.step_checks.permission_prompt_closed = true;
            let question = finish.question.as_deref().unwrap_or_default();
            return match ui.ask_user(&finish.summary, question, &finish.options) {
                Some(answer) if !answer.trim().is_empty() => ToolOutput {
                    execution: Default::default(),
                    data: None,
                    text: format!("User response: {answer}"),
                    is_error: false,
                },
                _ if !ui.interactive_input() => {
                    self.step_checks.finish_accepted = true;
                    ToolOutput {
                        execution: Default::default(),
                        data: None,
                        text: finish.text,
                        is_error: false,
                    }
                }
                _ => refused(
                    "The input request was cancelled; continue without it or ask again interactively.",
                ),
            };
        }

        self.step_checks.finish_accepted = true;
        ToolOutput {
            execution: Default::default(),
            data: None,
            text: "Turn outcome accepted.".into(),
            is_error: false,
        }
    }
}
