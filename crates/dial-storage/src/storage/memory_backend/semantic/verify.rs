//! Explicit embedding readiness probe. Never used by discovery, list or assignment.
use super::{Embedder, EmbeddingMode, EmbeddingSource, Layout, build_embedder, role_from_config};
use crate::llm::catalog::readiness::{
    Capabilities, Evidence, Readiness, ReadinessState, Role, RoleVerifiers, VerifyContext,
};
use anyhow::{Result, ensure};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

pub fn register_embedding_verifier(registry: &mut RoleVerifiers) {
    registry.register(Role::Embedding, verify);
}

fn verify(ctx: &VerifyContext<'_>) -> Readiness {
    use ReadinessState::{NeedsSetup, Ready, Unverified};
    let mut config = ctx.config.clone();
    config
        .model_roles
        .insert("embedding".into(), ctx.entry.selection.clone());
    let semantic = &mut config.memory.semantic;
    if !semantic.embedding_base_url.trim().is_empty() || !semantic.embedding_model.trim().is_empty()
    {
        return Readiness::new(NeedsSetup, Evidence::Route).reason(
            "embedding_override",
            "Clear the explicit semantic-memory endpoint and model overrides before verifying the assigned embedding route; they take precedence over the role.",
        );
    }
    semantic.embedding = EmbeddingMode::Auto;
    let role = role_from_config(&config);
    if !matches!(role, Ok(Some(_))) {
        return Readiness::new(NeedsSetup, Evidence::Route).reason(
            "embedding_adapter_unavailable",
            "Dial needs a supported MLX embedding checkpoint or an OpenAI-compatible, Ollama, or Gemini embeddings endpoint for this model.",
        );
    }
    let local = matches!(role, Ok(Some(EmbeddingSource::Mlx { .. })));
    let Layout { user_dir, .. } = ctx.layout;
    let Ok(Some(mut embedder)) = build_embedder(&config.memory.semantic, role, user_dir) else {
        return Readiness::new(NeedsSetup, Evidence::Route).reason(
            "embedding_route_setup",
            "Check the embedding operation URL, provider credentials, and custom headers.",
        );
    };
    let budget = Duration::from_secs(config.memory.semantic.embedding_timeout_secs.clamp(1, 30));
    let deadline = Instant::now() + budget;
    let _guard = super::super::DeadlineGuard::start(budget, ctx.cancel.clone());
    let fingerprint = super::index::fingerprint(embedder.as_ref());
    match probe_dimension(embedder.as_mut(), deadline, ctx.cancel.clone()) {
        Ok(_) if super::index::fingerprint(embedder.as_ref()) != fingerprint => {
            Readiness::new(Unverified, Evidence::Probe).reason("embedding_route_changed", "The embedding route or revision changed during verification. Retry against the new route.")
        }
        Ok(dimension) => {
            let ready = Readiness::new(Ready, Evidence::Probe)
                .with_capabilities(Capabilities { dimension: Some(dimension), ..Default::default() });
            if embedder.revision().is_some() {
                ready
            } else {
                ready.reason("revision_unknown", "Verified finite vectors at a stable dimension. The route did not report a model revision; use /memory rebuild vectors if the model changes at this ID.")
            }
        }
        Err(_) if ctx.cancel.load(Ordering::Relaxed) || Instant::now() >= deadline => {
            Readiness::new(Unverified, Evidence::Probe).reason("embedding_probe_interrupted", "The embedding check was cancelled or timed out. Retry once the model is available.")
        }
        Err(error) if error.downcast_ref::<super::EmbeddingStatus>().is_some_and(|e| matches!(e.0, 401 | 403 | 404 | 405 | 501)) => {
            Readiness::new(NeedsSetup, Evidence::Probe).reason("embedding_operation_unavailable", "Verify that this model is served on the embeddings operation and the configured credentials have access.")
        }
        Err(_) => Readiness::new(Unverified, Evidence::Probe).reason(
            "embedding_probe_failed",
            if local {
                "The local MLX worker did not produce valid, stable-dimension vectors. Check the installed Python and MLX-VLM runtime, then retry."
            } else {
                "The embeddings operation did not return valid, stable-dimension vectors. Check the endpoint, model, and runtime, then retry."
            },
        ),
    }
}

pub(super) fn probe_dimension(
    embedder: &mut dyn Embedder,
    deadline: Instant,
    cancel: Arc<AtomicBool>,
) -> Result<usize> {
    let mut previous = None;
    for inputs in [
        [
            "Dial embedding check: northern lakes",
            "Dial embedding check: square tiles",
        ],
        [
            "Dial embedding check: public transit",
            "Dial embedding check: orchard fruit",
        ],
    ] {
        ensure!(
            !cancel.load(Ordering::Relaxed) && Instant::now() < deadline,
            "embedding probe cancelled or timed out"
        );
        let inputs = inputs.map(str::to_owned);
        let vectors = embedder.embed_until(&inputs, deadline, cancel.clone())?;
        ensure!(
            !cancel.load(Ordering::Relaxed) && Instant::now() < deadline,
            "embedding probe cancelled or timed out"
        );
        let dimension = super::index::vector_dimension(&vectors, inputs.len())?;
        ensure!(
            previous.is_none_or(|previous| previous == dimension),
            "embedding endpoint changed dimension across requests"
        );
        previous = Some(dimension);
    }
    previous.ok_or_else(|| anyhow::anyhow!("embedding probe returned no vectors"))
}
