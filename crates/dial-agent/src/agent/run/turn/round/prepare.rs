//! Journal and admit the exact assistant batch before any call runs.
use super::*;

impl Agent<'_> {
    pub(super) fn prepare_batch(
        &mut self,
        turn: &TurnState<'_>,
        engine: &mut crate::agent::run::engine::Engine,
        schemas: &[Value],
        ui: &mut dyn Ui,
        round: &Round,
    ) -> Result<BatchState> {
        let reply = &round.reply;
        let single_call = round.single_call;
        let repeat_streak = &round.repeat_streak;
        let narration_warning = engine.narration.observe(reply);
        self.edit_preview_intercepted = false;
        let mut journal_schemas = std::borrow::Cow::Borrowed(schemas);
        if !round.deferred_calls.is_empty() {
            journal_schemas
                .to_mut()
                .extend(round.deferred_calls.values().cloned());
        }
        let mut assistant =
            crate::tools::surface::contracts::assistant_message(reply, &journal_schemas, &self.ext);
        if !self.local_profile_active() {
            crate::agent::window::file_handles::capture_calls(&self.workspace, &mut assistant);
        }
        self.push(assistant)?;
        // The assistant entry is the batch's write-ahead record, including calls which
        // may launch together. An append alone is not a durable admission.
        self.session.sync_tool_boundary()?;
        if !reply.tool_calls.is_empty()
            && engine.pending_refusal().is_none()
            && !self.interrupt.load(Ordering::SeqCst)
        {
            let opening_speech = reply
                .tool_calls
                .first()
                .filter(|call| {
                    call.name == "tts"
                        && self.can_offer_live_speech()
                        && round.argument_errors.is_empty()
                        && call_form_error(call, schemas, &turn.names).is_none()
                })
                .and_then(|call| call.arguments["text"].as_str());
            ui.before_tool_batch(&reply.text, opening_speech);
        }
        // Past the stronger guidance, an identical repeat is answered with its earlier result
        // instead of running again. Only the repeated call set qualifies; anything else runs.
        let duplicates = repeat_streak
            .as_ref()
            .filter(|repeat| {
                round.argument_errors.is_empty()
                    && repeat.count > crate::agent::safety::stream_guards::TOOL_CALL_LOOP_THRESHOLD
            })
            .and_then(|repeat| repeat.short_circuit(&reply.tool_calls));
        if !reply.text_calls_lifted
            && duplicates.is_none()
            && (!single_call || reply.tool_calls.len() <= 1)
            && engine.pending_refusal().is_none()
            && !self.interrupt.load(Ordering::SeqCst)
        {
            for (index, call) in reply.tool_calls.iter().enumerate().skip(1) {
                if !round.argument_errors.contains_key(&index)
                    && call_form_error(call, schemas, &turn.names).is_none()
                    && engine.rejection_at(&self.workspace, call).is_none()
                {
                    self.warm_speculative_read(call);
                }
            }
        }
        self.drain_background_check(ui, false);
        if duplicates.is_some() {
            ui.event(&crate::agent::ui::ui_event::UiEvent::new(crate::agent::ui::ui_event::EventKind::Recovery, "Repeated tool call not executed; the earlier identical result is already in context"));
        }
        if self.config.experimental.batch_approvals
            && !reply.text_calls_lifted
            && !self.hermetic
            && !self.plan_mode
            && !single_call
            && duplicates.is_none()
            && engine.pending_refusal().is_none()
            && !self.interrupt.load(Ordering::SeqCst)
            && self.approval() == crate::config::types::Approval::Ask
        {
            let prepared: Vec<_> = reply
                .tool_calls
                .iter()
                .take(32)
                .enumerate()
                .filter_map(|(index, call)| {
                    if !matches!(call.name.as_str(), "edit" | "write" | "ast_edit")
                        || round.argument_errors.contains_key(&index)
                        || call_form_error(call, schemas, &turn.names).is_some()
                        || engine.rejection_at(&self.workspace, call).is_some()
                        || crate::agent::safety::hooks::wanted_for_tool(
                            self.tool_hooks(),
                            "pre_tool_use",
                            &call.name,
                        )
                    {
                        return None;
                    }
                    let mut effective = call.clone();
                    crate::agent::window::file_handles::expand(&self.workspace, &mut effective)
                        .ok()?;
                    if self
                        .always
                        .iter()
                        .any(|rule| rule.matches(&effective, self.workspace.root()))
                    {
                        return None;
                    }
                    Some(effective)
                })
                .collect();
            if prepared.len() > 1 {
                let choices = ui.approve_batch(&prepared, self.interrupt.as_ref());
                self.pending_batch_approvals = prepared
                    .into_iter()
                    .enumerate()
                    .map(|(index, call)| (call, choices.get(index) == Some(&true)))
                    .collect();
            }
        }
        let single_call_first_ran = single_call
            && reply.tool_calls.len() > 1
            && reply.tool_calls.first().is_some_and(|first| {
                let first_form_ok = if let Some(schema) = round.deferred_calls.get(&0) {
                    call_form_error(
                        first,
                        std::slice::from_ref(schema),
                        std::slice::from_ref(&first.name),
                    )
                    .is_none()
                } else {
                    call_form_error(first, schemas, &turn.names).is_none()
                };
                crate::agent::safety::approval::parallel_read(
                    &self.ext,
                    &first.name,
                    &first.arguments,
                ) && !round.argument_errors.contains_key(&0)
                    && first_form_ok
                    && engine.rejection_at(&self.workspace, first).is_none()
            });
        Ok(BatchState {
            narration_warning,
            duplicates,
            single_call_first_ran,
            ..Default::default()
        })
    }
}
