//! Readiness for the exact typed decision route; no inherited small/main fallback.
use super::{Question, parse_choice, typesafe, with_backend};
use crate::config::{laya, types::Config};
use crate::llm::catalog::{
    ModelEntry,
    readiness::{Capabilities, Evidence, Readiness, ReadinessState, Role, VerifyContext},
};
use std::sync::atomic::Ordering;

const PROBE_TIMEOUT_SECS: u64 = 45;
const QUESTION: Question<'static> = Question {
    question: "Which of these is a color?",
    choices: &["blue", "triangle"],
    criteria: &[],
    context: "Synthetic model compatibility check.",
};

fn capabilities(provider: &str) -> Capabilities {
    Capabilities {
        // This is a harness declaration, not a second observation from the shared probe.
        active_message_steering: Some(provider != typesafe::PROVIDER),
        ..Capabilities::default()
    }
}

/// Local-only prerequisites for the selected decision adapter; no completion is attempted.
pub fn decision_role_readiness(config: &Config, entry: &ModelEntry) -> Readiness {
    use ReadinessState::{NeedsSetup, Unverified};
    let provider = entry.selection.provider.as_str();
    let readiness = if config
        .providers
        .get(provider)
        .is_some_and(|spec| spec.is_reset())
    {
        Readiness::new(NeedsSetup, Evidence::Route).reason(
            "provider_disabled",
            "Configure this provider in /providers.",
        )
    } else {
        match provider {
            laya::PROVIDER if config.laya.validate().is_err() => {
                Readiness::new(NeedsSetup, Evidence::Route).reason(
                    "laya_config_invalid",
                    "Configure the implemented Laya engine and a loopback Laya endpoint.",
                )
            }
            laya::PROVIDER if laya::expected_checkpoint(&config.laya).is_none() => {
                Readiness::new(NeedsSetup, Evidence::Runtime).reason(
                    "laya_checkpoint_missing",
                    "Install a Laya checkpoint with `dial laya install --checkpoint PATH` or configure an existing checkpoint.",
                )
            }
            typesafe::PROVIDER if !typesafe::credential_configured() => {
                Readiness::new(NeedsSetup, Evidence::Route).reason(
                    "typesafe_credential_missing",
                    "Set TYPESAFE_API_KEY to use TypeSafe System One.",
                )
            }
            laya::PROVIDER | typesafe::PROVIDER => Readiness::new(Unverified, Evidence::Declared)
                .reason("decision_probe_required", "Verify the dedicated typed decision service."),
            _ if !entry.supports_chat() => Readiness::new(NeedsSetup, Evidence::Metadata)
                .reason("decision_adapter_missing", "This checkpoint has no typed decision or chat adapter."),
            _ => crate::llm::catalog::local_checkpoint_readiness(config, entry)
                .remove(&Role::Chat)
                .filter(|readiness| readiness.state == NeedsSetup)
                .unwrap_or_else(|| Readiness::new(Unverified, Evidence::Route).reason(
                    "decision_probe_required", "Verify that this chat model can answer a typed choice question.",
                )),
        }
    };
    readiness.with_capabilities(capabilities(provider))
}

/// Ask one synthetic choice using the selected production backend, without reading or writing cache.
pub fn verify_decision_role(context: &VerifyContext<'_>) -> Readiness {
    let preflight = decision_role_readiness(context.config, context.entry);
    if preflight.state == ReadinessState::NeedsSetup {
        return preflight;
    }
    let mut config = context.config.clone();
    config
        .model_roles
        .insert("decision".into(), context.entry.selection.clone());
    config.worker_timeout_secs = bounded_timeout(config.worker_timeout_secs);
    config.laya.timeout_secs = bounded_timeout(config.laya.timeout_secs);
    // A role check isn't authorization to fetch a checkpoint through a managed runtime.
    if super::judge_uses_laya(&config)
        && config
            .laya
            .checkpoint
            .as_deref()
            .is_some_and(|checkpoint| !std::path::Path::new(checkpoint).is_dir())
    {
        config.laya.auto_start = false;
    }
    let caps = capabilities(&context.entry.selection.provider);
    let result = with_backend(&config, None, context.cancel.clone(), |backend, _| {
        let answer = backend.answer(&QUESTION, false)?;
        Ok(choice_readiness(&answer.text, caps.clone()))
    });
    if context.cancel.load(Ordering::SeqCst) {
        return Readiness::new(ReadinessState::Unverified, Evidence::Probe)
            .reason(
                "decision_probe_cancelled",
                "The typed decision check was interrupted.",
            )
            .with_capabilities(caps);
    }
    result.unwrap_or_else(|_| {
        Readiness::new(ReadinessState::Unverified, Evidence::Probe)
            .reason(
                "decision_probe_failed",
                "The selected route did not return a typed decision. Check its setup and try again.",
            )
            .with_capabilities(caps)
    })
}

fn bounded_timeout(seconds: u64) -> u64 {
    if seconds == 0 {
        PROBE_TIMEOUT_SECS
    } else {
        seconds.min(PROBE_TIMEOUT_SECS)
    }
}

fn choice_readiness(text: &str, mut capabilities: Capabilities) -> Readiness {
    if parse_choice(text, QUESTION.choices).is_ok() {
        capabilities.shared_judgment = Some(true);
        Readiness::new(ReadinessState::Ready, Evidence::Probe).with_capabilities(capabilities)
    } else {
        Readiness::new(ReadinessState::Unverified, Evidence::Probe)
            .reason(
                "decision_choice_invalid",
                "The reply was not a valid listed choice.",
            )
            .with_capabilities(capabilities)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decision_probe_accepts_only_listed_choices_and_keeps_steering_separate() {
        for (reply, state) in [
            (r#"{"choice":"blue"}"#, ReadinessState::Ready),
            (r#"{"choice":"red"}"#, ReadinessState::Unverified),
            ("blue", ReadinessState::Unverified),
        ] {
            for (provider, steer) in [
                (typesafe::PROVIDER, false),
                (laya::PROVIDER, true),
                ("openai", true),
            ] {
                let result = choice_readiness(reply, capabilities(provider));
                assert_eq!(result.state, state);
                let caps = result.capabilities.unwrap();
                assert_eq!(caps.active_message_steering, Some(steer));
                assert_eq!(
                    caps.shared_judgment,
                    (state == ReadinessState::Ready).then_some(true)
                );
            }
        }
    }

    #[test]
    fn laya_verification_probes_the_selected_service_even_with_a_cached_choice() {
        use super::super::{cache, key_for, now_secs};
        use crate::config::paths::Layout;
        use crate::llm::{fake, model_config::ModelSelection};
        use serde_json::json;

        let home = tempfile::tempdir().unwrap();
        let layout = Layout {
            user_dir: home.path().to_path_buf(),
            project_root: home.path().to_path_buf(),
            project_dir: home.path().to_path_buf(),
            state_dir: home.path().to_path_buf(),
        };
        let cache = cache::Cache::open(&cache::default_path(home.path()).unwrap(), 60, 10).unwrap();
        cache
            .put(&key_for("laya:/fixture", &QUESTION), "blue", now_secs())
            .unwrap();
        let health = json!({"service":"dial-laya","protocol":1,"status":"ok","busy":false,"checkpoint":"/fixture","device":"cpu"});
        let entry = ModelEntry {
            selection: ModelSelection::new(laya::PROVIDER, laya::JUDGE_MODEL),
            label: "Laya".into(),
            source: "decision".into(),
            available: true,
            metadata: Default::default(),
        };
        for (choice, expected) in [
            ("blue", ReadinessState::Ready),
            ("invalid", ReadinessState::Unverified),
        ] {
            let service = fake::serve(vec![
                fake::json(200, &health),
                fake::json(200, &json!({"answers":{"choice":{"choice":choice}}})),
            ]);
            let main = fake::serve(vec![]);
            let mut config: Config = serde_json::from_value(json!({
                "provider":"lm-studio", "model":"main", "endpoint":{"base_url": format!("{}/v1", main.url)},
            })).unwrap();
            config.user_dir = home.path().to_path_buf();
            config.laya.endpoint = service.url.clone();
            config.laya.checkpoint = Some("/fixture".into());
            let readiness = verify_decision_role(&VerifyContext {
                role: Role::Decision,
                entry: &entry,
                config: &config,
                layout: &layout,
                cancel: Default::default(),
            });
            assert_eq!(readiness.state, expected, "{readiness:?}");
            let requests = service.requests();
            assert_eq!(requests.len(), 2);
            assert!(fake::request_line(&requests[1]).starts_with("POST /v1/predict"));
            assert!(main.requests().is_empty());
        }
    }
}
