//! Explicit text-only operation probe. Use the normal exact-selection backend builder and the
//! shell diagnostic's single-attempt budget, not an interactive session or fallback chain.

use crate::agent::model::diagnostic_budget;
use crate::llm::{Chat, catalog};
use catalog::readiness::{Evidence, Readiness, ReadinessState, Role, VerifyContext};
use serde_json::json;
use std::sync::atomic::Ordering;

pub(super) fn verify_chat_role(ctx: &VerifyContext<'_>) -> Readiness {
    if ctx.entry.selection.provider == "mlx" && ctx.entry.selection.base_url.is_none() {
        let mut local = catalog::local_checkpoint_readiness(ctx.config, ctx.entry);
        match local.remove(&Role::Chat) {
            Some(readiness) if readiness.state == ReadinessState::NeedsSetup => return readiness,
            None => {
                return Readiness::new(ReadinessState::NeedsSetup, Evidence::Metadata).reason(
                    "chat_role_not_supported",
                    "This checkpoint does not expose a chat operation.",
                );
            }
            _ => {}
        }
    }

    let selected = ctx.config.with_selection(&ctx.entry.selection);
    const MAX_TOKENS: u32 = 32;
    let reply =
        diagnostic_budget::within_budget(&ctx.cancel, diagnostic_budget::BUDGET, |cancel| {
            let mut backend = diagnostic_budget::backend(&selected, MAX_TOKENS)?;
            let request = Chat {
                messages: vec![json!({"role": "user", "content": "Reply with OK."})],
                tools: Vec::new(),
                temperature: 0.0,
                max_tokens: MAX_TOKENS,
                seed: None,
            };
            backend.chat_with_control(
                None,
                &request,
                diagnostic_budget::BUDGET_SECS,
                None,
                &mut |_| {},
                cancel,
            )
        });
    match reply {
        Ok(reply) if usable_completion(&reply) => {
            // This is a text probe only. It establishes neither vision nor tool calling.
            Readiness::new(ReadinessState::Ready, Evidence::Probe)
        }
        Ok(_) => Readiness::new(ReadinessState::Unverified, Evidence::Probe).reason(
            "chat_probe_no_text", "The route did not return a usable text completion."),
        Err(_) if ctx.cancel.load(Ordering::SeqCst) => Readiness::new(ReadinessState::Unverified, Evidence::Probe).reason(
            "chat_probe_interrupted", "Chat verification was interrupted or reached its time limit."),
        Err(_) => Readiness::new(ReadinessState::Unverified, Evidence::Probe).reason(
            "chat_probe_failed", "The selected route could not complete the text probe. Check the runtime, checkpoint template, or provider setup and try again."),
    }
}

fn usable_completion(reply: &crate::llm::Reply) -> bool {
    reply.finish_reason == "stop" && !reply.text.trim().is_empty() && reply.tool_calls.is_empty()
}

#[cfg(test)]
mod tests {
    #[test]
    fn text_probe_requires_visible_text_and_a_normal_terminal_finish() {
        for (text, finish, expected) in [
            ("OK", "stop", true),
            ("  ", "stop", false),
            ("OK", "", false),
            ("OK", "refusal", false),
            ("OK", "length", false),
            ("OK", "tool_calls", false),
        ] {
            let reply = crate::llm::Reply {
                text: text.into(),
                finish_reason: finish.into(),
                ..Default::default()
            };
            assert_eq!(
                super::usable_completion(&reply),
                expected,
                "{text:?}, {finish:?}"
            );
        }
    }
}
