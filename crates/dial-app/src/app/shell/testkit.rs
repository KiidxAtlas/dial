//! Real shell state with an in-memory terminal and isolated settings; no model or TTY required.
use super::Shell;
use crate::agent::Agent;
use crate::app::core::App;
use crate::llm::provider::{Backend, ProviderKind};
use crate::storage::session::Session;
use crate::ui::term;

/// An agent on `session` whose endpoint is never contacted.
pub(super) fn agent(app: &App, session: Session) -> Agent<'_> {
    let backend = Backend::new(
        ProviderKind::Endpoint {
            base_url: "http://127.0.0.1:9/v1".into(),
            model: "fixture".into(),
            api_key: None,
        },
        "unused-python".into(),
        1,
    );
    Agent::interactive(
        &app.config,
        backend,
        app.layout.clone(),
        session,
        None,
        None,
        app.interrupt.clone(),
    )
    .unwrap()
}

/// A model `app` has a reasoning profile for, with the level to choose. Needs no credentials, and
/// nothing contacts it.
pub(crate) fn reasoning_model(
    app: &mut App,
) -> (
    crate::llm::model_config::ModelSelection,
    crate::llm::profiles::ReasoningEffort,
) {
    let profile = serde_json::from_value(serde_json::json!({
        "provider": "kept", "model": "kept-model", "reasoning_effort": "low",
        "capabilities": {"reasoning": "openai-effort", "reasoning_efforts": ["low", "high"]}
    }))
    .unwrap();
    app.config.model_profiles.insert("kept".into(), profile);
    (
        crate::llm::model_config::ModelSelection {
            provider: "kept".into(),
            model: "kept-model".into(),
            base_url: Some("http://127.0.0.1:9/v1".into()),
            protocol: Some(crate::llm::model_config::ApiProtocol::ChatCompletions),
            ..Default::default()
        },
        crate::llm::profiles::ReasoningEffort::High,
    )
}

pub(in crate::app) fn shell() -> (tempfile::TempDir, tempfile::TempDir, App, Shell) {
    let (home, project, layout, _) = crate::app::tests::config();
    crate::config::settings_store::save_config(
        &layout,
        crate::config::settings_store::Scope::Project,
        &[crate::config::settings_store::Change::Set {
            path: "sandbox.allow_network".into(),
            value: false.into(),
        }],
    )
    .unwrap();
    let config = crate::config::types::Config::load(&layout, None).unwrap();
    let app = App::new(
        layout,
        config,
        toml::Table::new(),
        Default::default(),
        vec![],
        Default::default(),
    )
    .unwrap();
    let shell = Shell::with_terminal(
        &app,
        String::new(),
        term::with_writer(Box::new(std::io::sink()), (100, 30)),
    )
    .unwrap();
    // These tests exercise panel routing, not provider discovery. Cache an empty catalog so
    // opening Providers/Models cannot probe the network or use the operator's environment.
    shell.catalog.slot.lock().unwrap().1 = Some(Default::default());
    (home, project, app, shell)
}
