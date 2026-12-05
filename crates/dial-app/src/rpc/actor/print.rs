//! The optional unattended profile of the native `send` request. This module adds print
//! settlement (structured answers and one-shot memory drain), not a second turn runner.
use super::*;
use crate::agent::{TurnOutcome, TurnReport};
use crate::cli::print_output::{self, Checked};

const MEMORY_BUDGET: Duration = Duration::from_secs(20);

pub(super) struct Request<'a> {
    schema: Option<&'a Value>,
    pub review: Option<&'a crate::cli::review::Run>,
    pub private: bool,
}

impl<'a> Request<'a> {
    pub fn parse(
        method: &Value,
        params: &'a Value,
        acp: bool,
        private: Option<&'a PrintEngine>,
    ) -> Result<Option<Self>> {
        let invalid = |message| coded(ErrorCode::InvalidParams, message);
        let unattended = match params.get("unattended") {
            None => false,
            Some(value) => value
                .as_bool()
                .ok_or_else(|| invalid("params.unattended must be a boolean"))?,
        };
        let schema = params.get("output_schema");
        if !unattended {
            if schema.is_some() || private.is_some() {
                return Err(invalid("an unattended send is required"));
            }
            return Ok(None);
        }
        if acp || method != "send" {
            return Err(invalid("unattended turns require native RPC send"));
        }
        if let Some(schema) = schema {
            crate::agent::window::output_schema::check_schema(schema).map_err(|error| {
                coded(
                    ErrorCode::InvalidParams,
                    format!("invalid output_schema: {error}"),
                )
            })?;
        }
        let review = private.and_then(|private| private.review.as_ref());
        if review.is_some() && schema.is_some() {
            return Err(invalid("review does not accept an output schema"));
        }
        Ok(Some(Self {
            schema,
            review,
            private: private.is_some(),
        }))
    }

    pub fn settle(
        &self,
        agent: &mut Agent<'_>,
        ui: &mut RpcUi,
        initial: Result<TurnReport>,
        completed_before: u64,
    ) -> Result<(TurnReport, Value)> {
        let mut fields = json!({});
        let report = match (initial, self.schema) {
            (Ok(report), Some(schema)) => {
                let retries = agent.effective_config().task.max_schema_retries;
                print_output::enforce(report, schema, retries, |prompt| {
                    if self.private {
                        agent.turn_with_goal_preserving_interrupt(prompt, ui)
                    } else {
                        agent.turn_preserving_interrupt(prompt, ui)
                    }
                })
                .map(|checked| match checked {
                    Checked::Valid(report, value) => {
                        fields["structured"] = value;
                        report
                    }
                    Checked::Rejected(report, error) => {
                        fields["schema_error"] = json!(error);
                        report
                    }
                })
            }
            (report, _) => report,
        };
        let completed = if self.review.is_some() {
            report.is_ok()
        } else {
            agent.metrics().turns_completed > completed_before
        };
        if self.private && completed && report.is_ok() && self.review.is_none() {
            agent.finish_memory_before_exit(ui, MEMORY_BUDGET);
        }
        let (total, turn) = agent.usage();
        match report {
            Ok(report) => {
                fields["completed"] = json!(completed);
                fields["usage"] = json!({"total":total,"turn":turn});
                Ok((report, fields))
            }
            Err(error) => {
                ui.out
                    .emit(json!({"event":"usage_breakdown","total":total,"turn":turn}));
                Err(anyhow::anyhow!(crate::agent::user_failure_text(&error)))
            }
        }
    }
}

pub(super) fn review(
    agent: &mut Agent<'_>,
    review: &crate::cli::review::Run,
    ui: &mut RpcUi,
) -> Result<TurnReport> {
    agent
        .review_target(&review.target, &review.guidance, ui)
        .map(|text| TurnReport {
            text,
            outcome: TurnOutcome::Completed,
            steps: 0,
            interrupted: false,
            trajectory: None,
        })
}

pub(super) fn apply_launch(agent: &mut Agent<'_>, print: &PrintEngine) -> Result<()> {
    agent.set_launch_modes(print.modes.advisor, print.modes.external_thinking);
    let mut roots = print.add_dirs.clone();
    for dir in agent.session().additional_dirs() {
        if !dir.is_dir() {
            eprintln!(
                "dial: skipping missing workspace directory {}",
                dir.display()
            );
        } else if !roots.contains(dir) {
            roots.push(dir.clone());
        }
    }
    if !roots.is_empty() {
        agent.add_workspace_roots(&roots)?;
        agent.persist_workspace_roots()?;
    }
    Ok(())
}
