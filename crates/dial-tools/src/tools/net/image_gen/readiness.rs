//! Image role compatibility through the actual image generator, not a vision-input flag.
use super::{
    DEFAULT_SIZE, Format, MAX_IMAGES, Request, Target, Wire, configured_size, customized,
    decode_bounded, edit_unsupported, launched_by_dial, native, request_image, resolve, selected,
    start_local_route, supported,
};
use crate::config::types::Config;
use crate::llm::catalog::{
    ModelEntry,
    readiness::{Capabilities, Evidence, Readiness, ReadinessState, VerifyContext},
};
use crate::llm::{local_format, profiles::ImageGenerationApi, server::image};
use std::sync::atomic::Ordering;

const PROBE_TIMEOUT_SECS: u64 = 90;

/// Check the real image-role resolver and installed runtime without contacting the provider.
pub fn image_role_readiness(config: &Config, entry: &ModelEntry) -> Readiness {
    match candidate_route(config, entry, false) {
        Ok(target) => Readiness::new(ReadinessState::Unverified, Evidence::Route)
            .reason(
                "image_probe_required",
                "Verify that this route returns a decodable generated image.",
            )
            .with_capabilities(capabilities(&target)),
        Err(readiness) => readiness,
    }
}

fn candidate_route(
    config: &Config,
    entry: &ModelEntry,
    probing: bool,
) -> Result<Target, Readiness> {
    let mut candidate = config.clone();
    candidate
        .model_roles
        .insert("image".into(), entry.selection.clone());
    if !customized(&candidate.image)
        && let Some(local) = crate::llm::catalog::local_checkpoint_readiness(config, entry)
            .remove(&crate::llm::catalog::readiness::Role::Image)
        && local.state == ReadinessState::NeedsSetup
    {
        return Err(local);
    }
    if customized(&candidate.image) {
        let selected = candidate.for_role("image").selection();
        // Explicit [image] settings win in production. Do not probe them on behalf of another
        // picker row (matching model names on different routes are common).
        if selected.model != candidate.image.model
            || selected.base_url.as_deref().is_none_or(|base| {
                base.trim_end_matches('/') != candidate.image.base_url.trim_end_matches('/')
            })
            || selected.account_id.is_some()
            || selected.provider == crate::llm::chatgpt::PROVIDER
        {
            return Err(Readiness::new(ReadinessState::NeedsSetup, Evidence::Route).reason(
                "image_settings_override", "Clear the explicit [image] endpoint and model settings to use this image role.",
            ));
        }
    }
    let target = resolve(&candidate).map_err(|error| {
        use ReadinessState::{NeedsSetup, Unverified};
        if error.is::<selected::HostedImageRefused>() {
            Readiness::new(NeedsSetup, Evidence::Route).reason(
                "image_account_ineligible", "This account refused its hosted image tool; select another account or image route.",
            )
        } else if error.is::<selected::MissingImageOutput>() {
            if entry.metadata.image_generation == Some(ImageGenerationApi::Disabled) {
                Readiness::new(NeedsSetup, Evidence::Metadata).reason(
                    "image_output_disabled", "Image generation is disabled for this model.",
                ).with_capabilities(Capabilities { text_to_image: Some(false), ..Default::default() })
            } else {
                Readiness::new(if probing || entry.supports_images() { NeedsSetup } else { Unverified }, Evidence::Route)
                    .reason("image_output_route_missing", "No supported image-output route is declared; configure image_generation for this model. Vision input alone cannot generate images.")
            }
        } else {
            Readiness::new(NeedsSetup, Evidence::Route).reason(
                "image_route_unavailable", "The image route cannot be configured. Check the provider, credential, endpoint, and local checkpoint components.",
            )
        }
    })?;
    if launched_by_dial(&target) {
        let missing = match target.wire {
            Wire::SdCpp if local_format::sd_server().is_none() => Some(image::MISSING_RUNTIME),
            Wire::MlxServe if local_format::mlx_serve().is_none() => Some(image::MISSING_MLX_SERVE),
            _ => None,
        };
        if let Some(detail) = missing {
            return Err(
                Readiness::new(ReadinessState::NeedsSetup, Evidence::Runtime)
                    .reason("image_runtime_missing", detail),
            );
        }
    }
    Ok(target)
}

fn capabilities(target: &Target) -> Capabilities {
    // A generate-only transport cannot edit. An adapter that can send edits does not prove
    // that this particular server/model accepts them, so leave that capability unknown.
    Capabilities {
        image_edit: edit_unsupported(target).map(|_| false),
        ..Default::default()
    }
}

/// One text-to-image request with discarded output. Verification never installs runtimes, writes
/// workspace images, retries the submission, or marks unsupported/unprobed edits as ready.
pub fn verify_image_role(context: &VerifyContext<'_>) -> Readiness {
    let cancelled = || context.cancel.load(Ordering::SeqCst);
    let cancelled_result = || {
        Readiness::new(ReadinessState::Unverified, Evidence::Probe).reason(
            "image_probe_cancelled",
            "The image output check was interrupted.",
        )
    };
    if cancelled() {
        return cancelled_result();
    }
    let mut target = match candidate_route(context.config, context.entry, true) {
        Ok(target) => target,
        Err(readiness) => return readiness,
    };
    let mut config = context.config.clone();
    config.image.timeout_secs = if config.image.timeout_secs == 0 {
        PROBE_TIMEOUT_SECS
    } else {
        PROBE_TIMEOUT_SECS.min(config.image.timeout_secs)
    };
    let caps = capabilities(&target);
    let size = configured_size(&target).unwrap_or_else(|| match target.wire {
        Wire::SdCpp | Wire::MlxServe => "256x256",
        Wire::OpenAi if target.model == "dall-e-2" => "256x256",
        _ if !supported(target.wire, &target.model).contains(&"size") => "auto",
        _ => DEFAULT_SIZE,
    });
    let expected_dimensions = match target.wire {
        Wire::OpenAi | Wire::MlxServe | Wire::SdCpp | Wire::Responses => size
            .split_once('x')
            .and_then(|(width, height)| Some((width.parse().ok()?, height.parse().ok()?))),
        // Other adapters send aspect ratios or workflows, not an exact pixel size.
        _ => None,
    };
    let png_only = matches!(target.wire, Wire::MlxServe | Wire::SdCpp | Wire::Responses);
    let result = (|| -> anyhow::Result<_> {
        let request = Request {
            prompt: "A single blue circle centered on a white background.",
            size,
            output: "verification.png",
            source: None,
            animation: None,
        };
        let _server = start_local_route(
            &mut target,
            config.image.timeout_secs,
            context.cancel.clone(),
        )?;
        let client = native::Client::new(&target, &config, context.cancel.clone());
        let images = request_image(&target, &config, &request, &client)?;
        client.check()?;
        Ok(images)
    })();
    let readiness = if cancelled() {
        cancelled_result()
    } else {
        match result {
            Ok(images) => return generated_result(&images, caps, expected_dimensions, png_only),
            Err(error) if error.is::<selected::HostedImageRefused>() => {
                Readiness::new(ReadinessState::NeedsSetup, Evidence::Probe).reason(
                    "image_account_ineligible", "This account refused its hosted image tool; select another account or image route.",
                )
            }
            Err(_) => Readiness::new(ReadinessState::Unverified, Evidence::Probe).reason(
                "image_probe_failed", "The selected route did not complete image generation. Check its setup and try again.",
            ),
        }
    };
    readiness.with_capabilities(caps)
}

fn generated_result(
    images: &[Vec<u8>],
    mut caps: Capabilities,
    expected_dimensions: Option<(u32, u32)>,
    png_only: bool,
) -> Readiness {
    let state = if !images.is_empty()
        && images.len() <= MAX_IMAGES
        && images.iter().all(|bytes| {
            let supported_format = match Format::detect(bytes) {
                Some(Format::Png) => true,
                Some(Format::Jpeg | Format::Webp) => !png_only,
                _ => false,
            };
            supported_format
                && decode_bounded(bytes).is_ok_and(|image| {
                    expected_dimensions.is_none_or(|size| size == (image.width(), image.height()))
                })
        }) {
        caps.text_to_image = Some(true);
        Readiness::new(ReadinessState::Ready, Evidence::Probe)
    } else {
        Readiness::new(ReadinessState::Unverified, Evidence::Probe).reason(
            "image_response_invalid", "The check did not return a decodable image in the format and dimensions expected by this route.",
        )
    };
    state.with_capabilities(caps)
}
