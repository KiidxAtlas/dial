//! Normalize executable calls and enforce guidance before admitting a tool round.
use super::*;

impl Agent<'_> {
    pub(super) fn admit_tool_round(
        &mut self,
        context: &mut StepContext<'_, '_>,
        engine: &mut crate::agent::run::engine::Engine,
        mut reply: llm::Reply,
        mut sent: SentRequest,
    ) -> Result<Phase<Round>> {
        let StepContext {
            turn, backend, ui, ..
        } = context;
        let turn = &mut **turn;
        let backend = &mut **backend;
        let ui = &mut **ui;
        turn.stall_continues = 0;
        // A provider can emit calls even when the request carried no schemas.
        if self.turn_no_tools {
            return self
                .stop_turn(
                    ui,
                    "The model requested tools, but tools are disabled for this turn.".into(),
                    sent.step + 1,
                )
                .map(crate::agent::run::engine::Tick::Finished)
                .map(ControlFlow::Break);
        }
        // Checked before repair and guidance, which would spend another request on calls that cannot run.
        if turn.final_step {
            // The wrap-up step answers; tools it still asks for would outlive the step limit.
            self.record(
                sent.step,
                "final_step_tools_withheld",
                json!({"calls":reply.tool_calls.len()}),
            )?;
            let mut text = reply.text.trim().to_owned();
            if text.is_empty()
                && let Some(findings) = self.worker_findings()
            {
                text = findings;
            }
            if !text.is_empty() {
                text.push_str("\n\n");
            }
            text.push_str(&format!(
                "The {} tool call(s) requested on the final step were not executed.\n\n{}",
                reply.tool_calls.len(),
                super::super::step_limit_reason(turn.budget.limit())
            ));
            return self
                .stop_turn(ui, text, sent.step + 1)
                .map(crate::agent::run::engine::Tick::Finished)
                .map(ControlFlow::Break);
        }
        let mut deferred_calls = std::collections::HashMap::new();
        // Offered calls whose arguments belong to another catalog tool (`bash` with `pty`): the
        // call is still refused by schema validation; its owners load for the next round and the
        // refusal names them. Keyed by reply position: (rejected keys, owners).
        let mut argument_routes = std::collections::HashMap::new();
        let mut argument_errors = std::collections::HashMap::new();
        if !self.hermetic {
            use crate::agent::run::public_tools;
            let catalog = self.catalog();
            // A catalog lookup can fill a schema omission for discovery, not an intentional
            // request restriction. In particular, the projected wire offer may be empty even
            // when the native contract was not (e.g. a provider hook removed every tool).
            let allow_deferred = self.direct_deferred_calls()
                && !sent.single_call
                && !sent.repairing
                && !reply.text_calls_lifted
                && sent
                    .request_tools
                    .iter()
                    .any(|schema| crate::llm::tool_offer::mark_of(schema).callable);
            let standalone = reply.tool_calls.len() == 1;
            for (index, call) in reply.tool_calls.iter_mut().enumerate() {
                let original = call.clone();
                let decoded = public_tools::decode_routed(call, &sent.request_tools);
                if matches!(decoded, Ok(true)) {
                    turn.repaired_calls.insert(call.id.clone());
                }
                if call.malformed_arguments {
                    if let Err(error) = decoded {
                        argument_errors.insert(index, error);
                    }
                    continue;
                }
                let canonical =
                    crate::agent::run::tool_compat::canonical_name(&call.name, &catalog);
                if decoded.is_err()
                    || !sent
                        .offer
                        .iter()
                        .any(|s| s["function"]["name"] == *canonical)
                {
                    // An eligible tool that is not loaded runs on its first call, alone or in a
                    // batch, under its own catalog schema. Nothing is added to the offer, and
                    // eligibility, unloads, schema validation and approval still apply.
                    // Legacy aliases and other spellings resolve to the catalog name first.
                    if allow_deferred {
                        let mut named = original.clone();
                        if canonical != call.name {
                            named.name = canonical.to_string();
                        }
                        if let Some((mut lowered, schema)) = public_tools::resolve_deferred_call(
                            self,
                            &named,
                            context.schemas,
                            &catalog,
                        ) {
                            let aliased = named.name != original.name;
                            let normalized =
                                schema
                                    .pointer("/function/parameters")
                                    .is_some_and(|parameters| {
                                        crate::agent::run::tool_compat::normalize(
                                            &lowered.name,
                                            parameters,
                                            &mut lowered.arguments,
                                        )
                                    });
                            if aliased {
                                ui.diagnostic(&format!(
                                    "Tool compatibility: {} -> {}",
                                    original.name, lowered.name
                                ));
                            }
                            if aliased || normalized {
                                turn.repaired_calls.insert(lowered.id.clone());
                            }
                            *call = lowered;
                            deferred_calls.insert(index, schema);
                            continue;
                        }
                    }
                    // An alias whose target could not run directly prepares a retry; the alias
                    // itself never executes against an omitted schema.
                    if allow_deferred
                        && standalone
                        && !self.stable_tool_offer()
                        && canonical != call.name
                        && self.tool_eligible(&canonical)
                        && !self.tool_routing.is_suppressed(&canonical)
                        && !sent
                            .offer
                            .iter()
                            .any(|s| s["function"]["name"] == *canonical)
                    {
                        self.activate_tools(&[canonical.to_string()])?;
                        argument_errors.insert(index, format!("This call was not executed. Retry `{canonical}` with its schema on the next request.").into());
                        continue;
                    }
                    argument_errors.insert(
                        index,
                        decoded.err().unwrap_or_else(|| {
                            format!("{} is not offered in this request", call.name).into()
                        }),
                    );
                    continue;
                }
                if canonical != call.name {
                    ui.diagnostic(&format!("Tool compatibility: {} -> {canonical}", call.name));
                    call.name = canonical.into_owned();
                    turn.repaired_calls.insert(call.id.clone());
                }
                if let Some(parameters) = sent
                    .offer
                    .iter()
                    .find(|s| s["function"]["name"] == call.name)
                    .and_then(|s| s.pointer("/function/parameters"))
                {
                    if crate::agent::run::tool_compat::normalize(
                        &call.name,
                        parameters,
                        &mut call.arguments,
                    ) {
                        turn.repaired_calls.insert(call.id.clone());
                    }
                    if let Err(reason) = crate::agent::run::public_tools::verify_native_offer(
                        call,
                        &sent.request_tools,
                    ) {
                        argument_errors.insert(index, reason.into());
                        continue;
                    }
                    if !self.stable_tool_offer()
                        && !self.plan_mode
                        && let Some(route) = self.argument_owners(call, &sent.offer)
                    {
                        argument_routes.insert(index, route);
                    }
                }
            }
            let mut owners: Vec<String> = argument_routes
                .values()
                .flat_map(|(_, owners): &(Vec<String>, Vec<String>)| owners.iter().cloned())
                .collect();
            owners.sort();
            owners.dedup();
            if !owners.is_empty() {
                self.activate_tools(&owners)?;
                ui.event(&crate::agent::ui::ui_event::UiEvent::new(
                    crate::agent::ui::ui_event::EventKind::Tools,
                    format!(
                        "Loaded {} for the next round: it accepts arguments the called tool rejected",
                        owners.join(", ")
                    ),
                ));
            }
        }
        if !self.hermetic {
            for (index, call) in reply.tool_calls.iter_mut().enumerate() {
                if argument_errors.contains_key(&index) {
                    continue;
                }
                if !self.scope_allows_call(call) {
                    argument_errors.insert(
                        index,
                        "action withheld by the configured tool selection"
                            .to_owned()
                            .into(),
                    );
                    continue;
                }
                if self.grant.is_some()
                    && matches!(call.name.as_str(), "edit" | "write")
                    && let Some(option) = crate::agent::verify::verify_tool::check_option(call)
                {
                    argument_errors.insert(
                        index,
                        format!(
                            "{} {option} requires the foreground controller's test runner; no mutation was executed. Workers can run their scoped tests through bash.",
                            call.name
                        )
                        .into(),
                    );
                    continue;
                }
                if let Err(error) =
                    crate::agent::window::file_handles::expand(&self.workspace, call)
                {
                    ui.notice(&format!("File reference refused: {error}"));
                    argument_errors
                        .insert(index, format!("File reference refused: {error}").into());
                }
            }
        }
        // Hermetic turns disable repair; its live endpoint probe is not evaluated either. A call
        // whose arguments were routed to another tool is corrected by naming that tool; forcing
        // it into some offered schema would pick an unrelated tool that tolerates the stray keys.
        if let Some(trigger) = self.constrained_repair_kind(
            turn,
            deferred_calls.is_empty() && argument_routes.is_empty() && argument_errors.is_empty(),
            &reply,
            &sent.offer,
            sent.profile.as_ref(),
            backend,
        ) {
            let form = reply.wire_form;
            return self
                .request_constrained_repair(
                    turn,
                    engine,
                    sent.step,
                    trigger,
                    Pending::new(sent.context_before, form),
                    ui,
                )
                .map(ControlFlow::Break);
        }
        // Compatibility can decode JSON containers and rename arguments. Recheck that exact
        // executable form before journaling any assistant/tool pair or prefetching a read.
        let mut normalized_rules =
            turn.rule_catalog
                .monitor(&turn.rule_root, &turn.rule_state, "main");
        let normalized_hit = normalized_rules.completed(&reply);
        if let Some(failure) = normalized_rules.failure {
            bail!("{failure}");
        }
        let normalized_deferred = normalized_rules.deferred;
        let scoped_paths = turn.rule_catalog.pending_paths(
            &turn.rule_root,
            &turn.rule_state,
            "main",
            &reply.tool_calls,
        );
        if normalized_hit.is_some() || scoped_paths.is_some() {
            record_rejected_reply(&self.usage_scope, backend, sent.repairing)?;
            return self.regenerate_for_guidance(
                turn,
                engine,
                sent.step,
                (normalized_hit, scoped_paths),
                Some("Applicable portable guidance must be delivered before the normalized tool attempt; no tools executed."),
                ui,
            ).map(ControlFlow::Break);
        }
        if !normalized_deferred.is_empty() {
            self.admit_rule_triggers_judged(turn, normalized_deferred, Vec::new(), ui)?;
        }
        if let (Some(warm), Some(sent)) = (&self.cache_warm, &sent.warm_request) {
            warm.settled(sent, &reply, &self.usage_scope);
        }
        if turn
            .rule_catalog
            .observe_paths(&turn.rule_root, &mut turn.rule_state, &reply.tool_calls)
            .map_err(anyhow::Error::msg)?
        {
            let mut control = self.session.control_state();
            turn.rule_state.save(&mut control);
            self.session.set_control_state(control)?;
        }
        // Recovered calls have no native streaming authority. Discard any prepared results;
        // the serial owner must obtain one-shot human approval for each call.
        if reply.text_calls_lifted {
            if let Some(streamed) = sent.streamed.as_mut() {
                streamed.invalidate();
            }
            sent.streamed = None;
        }
        Ok(ControlFlow::Continue(Round {
            step: sent.step,
            single_call: sent.single_call,
            reply,
            context_before: sent.context_before,
            request_tools: sent.request_tools,
            temperature: sent.temperature,
            max_tokens: sent.max_tokens,
            seed: sent.seed,
            deferred_calls,
            argument_routes,
            argument_errors,
            repeat_streak: sent.repeat_streak,
            streamed: sent.streamed,
            outcome: ToolOutcome::default(),
        }))
    }
}
