//! Remove bookkeeping without silently accepting unsupported model-message fields.
use serde_json::{Value, json};

/// Evidence pointers belong to the harness, not the chat template. Keep all other fields:
/// validation must still reject malformed messages and unsupported image-bearing examples.
pub fn canonical(message: &Value) -> Value {
    let mut message = message.clone();
    canonicalize(&mut message);
    message
}

/// Strip harness bookkeeping from an already-owned message without copying its payload.
pub fn canonicalize(message: &mut Value) {
    if let Some(object) = message.as_object_mut() {
        object.remove("dial_evidence");
        object.remove("dial_recall");
        object.remove("dial_model_content");
        object.remove("dial_model_tool_calls");
        object.remove("dial_file_handles");
        object.remove("dial_transient");
        object.remove("dial_generated_user");
        object.remove("dial_companion_notice");
        // Durable undo links stay in the session journal, not inference or training messages.
        object.remove("dial_checkpoint");
        object.remove("dial_identity_name");
        object.remove("dial_omni");
        object.remove("dial_context_request");
        object.remove("dial_prompt_band");
        // Request-tail markers: task context/latest-user notes and advisory-note priority.
        object.remove("dial_task_context");
        object.remove("dial_guidance");
        object.remove("dial_tool_contracts");
        object.remove("dial_execution_status");
        object.remove("dial_execution");
        // Typed unexecuted-result bookkeeping for the loop guard; never a chat-template field.
        object.remove("dial_result_origin");
        object.remove("dial_effects");
        // The typed text behind a turn-optimizer draft; the model sees only the draft.
        object.remove("dial_turn_draft");
        object.remove("dial_type");
        object.remove("dial_structured_text");
    }
}

/// How a route lays out the conversation on the wire. Dispatch decides it once from the resolved
/// route and reports it on the reply, so training capture records exactly the messages sent.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum WireForm {
    /// Messages are sent as the conversation holds them.
    #[default]
    Canonical,
    /// Strict local chat templates: one initial system message (see [`local`]).
    SingleSystemPrefix,
    /// An exact-model text tool dialect. Its messages use the same single-system prefix as
    /// [`WireForm::SingleSystemPrefix`]; the dialect's body projection is applied after
    /// serialization, so [`WireForm::training_example`] runs the identical projection.
    Dialect(super::tool_dialect::ToolDialect),
    /// A tool dialect whose inference body training cannot reproduce from messages and tools
    /// alone (see [`local_wire_form`]). It sends the messages of [`WireForm::SingleSystemPrefix`]
    /// and never produces a training example.
    UncapturedDialect,
    /// Local native tools with a wire-only prompt for explicit thinking handoffs.
    ThinkingHandoff,
}

impl WireForm {
    /// Whether text-lifted calls on this layout are evidence that the server's native tool parser
    /// needs fixing. An explicitly selected dialect expects its text calls, so only the plain
    /// layouts count. The match is exhaustive: a new form must decide.
    pub fn signals_parser_fault(self) -> bool {
        match self {
            Self::Canonical | Self::SingleSystemPrefix => true,
            Self::Dialect(_) | Self::UncapturedDialect | Self::ThinkingHandoff => false,
        }
    }

    /// Whether this form also rewrites the serialized request body, so [`WireForm::apply`] alone
    /// is not what the model saw: a tool dialect sends the tool catalog, earlier calls and their
    /// results as text. A capture that stores `apply`'s messages next to the native `tools` (a
    /// tool-recovery sample, for one) must skip these forms or build its record with
    /// [`WireForm::training_example`]. The match is exhaustive: a new form must decide.
    pub fn projects_body(self) -> bool {
        match self {
            Self::Canonical | Self::SingleSystemPrefix => false,
            Self::Dialect(_) | Self::UncapturedDialect | Self::ThinkingHandoff => true,
        }
    }

    /// The messages this form sends. Harness bookkeeping is still stripped later, at
    /// serialization; `local` needs the `dial_transient` marker to place request-local guidance.
    pub fn apply<'a>(self, messages: &'a [Value]) -> anyhow::Result<std::borrow::Cow<'a, [Value]>> {
        Ok(match self {
            Self::Canonical => std::borrow::Cow::Borrowed(messages),
            Self::SingleSystemPrefix
            | Self::Dialect(_)
            | Self::UncapturedDialect
            | Self::ThinkingHandoff
                if already_local(messages) =>
            {
                std::borrow::Cow::Borrowed(messages)
            }
            Self::SingleSystemPrefix
            | Self::Dialect(_)
            | Self::UncapturedDialect
            | Self::ThinkingHandoff => std::borrow::Cow::Owned(local(messages)?),
        })
    }

    pub(super) fn chat(
        self,
        request: &super::Chat,
    ) -> anyhow::Result<std::borrow::Cow<'_, super::Chat>> {
        Ok(match self.apply(&request.messages)? {
            std::borrow::Cow::Borrowed(_) => std::borrow::Cow::Borrowed(request),
            std::borrow::Cow::Owned(messages) => std::borrow::Cow::Owned(super::Chat {
                messages,
                tools: request.tools.clone(),
                temperature: request.temperature,
                max_tokens: request.max_tokens,
                seed: request.seed,
            }),
        })
    }

    /// The exact learnable example for `target` generated under this form, or an error when the
    /// example cannot be trained faithfully (the caller then skips it).
    ///
    /// Canonical and single-prefix forms keep the messages they sent plus the target. A tool
    /// dialect builds the same body inference builds (`messages` + `tools`, canonicalized, then
    /// `ToolDialect::project`) for both the context and the context-plus-target. The target is
    /// only accepted when the projected context is an exact prefix of the projected example and
    /// the projected target is an assistant turn; otherwise the wire the model saw and the
    /// trained wire would disagree.
    pub fn training_example(
        self,
        context: &[Value],
        tools: &[Value],
        target: Value,
    ) -> anyhow::Result<Value> {
        // The provider serializers omit engine-only offer and action routing metadata. A
        // retained tool set must not expose it or deduplicate on bytes the model never saw.
        let mut tools = tools.to_vec();
        tools
            .iter_mut()
            .for_each(super::tool_offer::strip_bookkeeping);
        let dialect = match self {
            Self::Dialect(dialect) => dialect,
            Self::UncapturedDialect => anyhow::bail!(
                "tool dialect request is not reproducible for training; skipping the example"
            ),
            Self::ThinkingHandoff => anyhow::bail!(
                "thinking handoff request uses a wire-only prompt; skipping the example"
            ),
            Self::Canonical | Self::SingleSystemPrefix => {
                let sent = self.apply(context)?;
                let mut messages: Vec<Value> = sent.iter().map(canonical).collect();
                messages.push(canonical(&target));
                return Ok(json!({"messages": messages, "tools": tools}));
            }
        };
        let sent = self.apply(context)?;
        let mut messages: Vec<Value> = sent.iter().map(canonical).collect();
        let inference = dialect_body(dialect, messages.clone(), &tools)?;
        messages.push(canonical(&target));
        let example = dialect_body(dialect, messages, &tools)?;
        let sent_messages = inference["messages"]
            .as_array()
            .map_or(&[][..], Vec::as_slice);
        let example_messages = example["messages"]
            .as_array()
            .map_or(&[][..], Vec::as_slice);
        anyhow::ensure!(
            example_messages.len() > sent_messages.len()
                && example_messages[..sent_messages.len()] == *sent_messages
                && inference["tools"] == example["tools"],
            "tool dialect projection of the target does not extend the projected request"
        );
        anyhow::ensure!(
            example_messages
                .last()
                .is_some_and(|message| message["role"] == "assistant"),
            "tool dialect projection of the target is not an assistant turn"
        );
        Ok(json!({"messages": example["messages"], "tools": example["tools"]}))
    }
}

/// The wire form a local route reports for training. `ToolDialect::project` reads only the
/// messages, the offered `tools` and `parallel_tool_calls == false` (one-call instruction). An
/// exact-model tool dialect is therefore captured only when the profile leaves the projected
/// inputs as the plain request has them: forced tool choice empties the tools before projection,
/// serial calls add the one-call instruction, strict or docker schema rewrites change the offered
/// schemas, and native repair replaces the text protocol. Such routes report
/// [`WireForm::UncapturedDialect`], so their captures are skipped instead of mis-trained.
/// Keep in step with `profiled_chat_body` and `ModelProfile::apply_openai`.
pub fn local_wire_form(profile: Option<&crate::llm::profiles::ModelProfile>) -> WireForm {
    if profile.is_some_and(|p| p.thinking_tool_calls && !p.force_tool_choice_none && !p.tool_repair)
    {
        return WireForm::ThinkingHandoff;
    }
    let Some(dialect) = profile.and_then(|p| p.tool_dialect) else {
        return WireForm::SingleSystemPrefix;
    };
    let plain = profile.is_some_and(|p| {
        !p.force_tool_choice_none
            && p.capabilities.parallel_tool_calls != Some(false)
            && !p.capabilities.strict_tools
            && !p.tool_repair
            && p.provider != "docker-model-runner"
    });
    if plain {
        WireForm::Dialect(dialect)
    } else {
        WireForm::UncapturedDialect
    }
}

/// The body a tool dialect sends: the request's messages (bookkeeping stripped, as serialization
/// does) and tools, projected exactly as `profiled_chat_body` projects them.
fn dialect_body(
    dialect: super::tool_dialect::ToolDialect,
    mut messages: Vec<Value>,
    tools: &[Value],
) -> anyhow::Result<Value> {
    for message in &mut messages {
        if let Some(object) = message.as_object_mut() {
            object.remove("dial_provider_content");
        }
    }
    let mut body = json!({"messages": messages, "tools": tools});
    dialect.project(&mut body)?;
    Ok(body)
}

fn already_local(messages: &[Value]) -> bool {
    messages
        .iter()
        .enumerate()
        .all(|(index, message)| match message["role"].as_str() {
            Some("system") => {
                index == 0 && message["dial_transient"] != true && message["content"].is_string()
            }
            Some("developer") => false,
            _ => true,
        })
}

/// Local chat templates commonly accept exactly one initial system message. Keep the
/// stable prefix there; like the Anthropic adapter, carry later/request-local guidance
/// as user messages at its original boundary rather than hoisting it over history.
/// This is a wire projection only: the canonical conversation is never rewritten. Use it through
/// [`WireForm::SingleSystemPrefix`] so dispatch and training capture share one decision.
pub fn local(messages: &[Value]) -> anyhow::Result<Vec<Value>> {
    use anyhow::Context;

    let mut projected: Vec<Value> = Vec::with_capacity(messages.len());
    let mut prefix = true;
    for message in messages {
        let instruction = matches!(message["role"].as_str(), Some("system" | "developer"));
        if prefix && instruction && message["dial_transient"] != true {
            let text = message["content"]
                .as_str()
                .context("local system instructions must have text content")?;
            if let Some(first) = projected.first_mut() {
                let content = first["content"].as_str().expect("validated system text");
                first["content"] = Value::String(format!("{content}\n\n{text}"));
            } else {
                let mut first = message.clone();
                first["role"] = Value::String("system".into());
                projected.push(first);
            }
        } else {
            prefix = false;
            let mut message = message.clone();
            if instruction {
                message["role"] = Value::String("user".into());
            }
            projected.push(message);
        }
    }
    Ok(projected)
}

#[cfg(test)]
mod tests;
