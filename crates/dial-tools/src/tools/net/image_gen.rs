//! `image_gen`: one generated or edited image from the resolved image service, written to a new
//! workspace file.
//!
//! Explicit image settings and roles win. Otherwise use main's image route, its provider's image
//! default, configured image profiles, then keyed provider defaults. Tool availability is independent
//! of main's vision capability. Automatic offering reads local state only; calls require approval.
//!
//! Per-model settings (`[image.models.*]`, edited by `/image settings`) apply to every request for
//! the matching model; each image API receives only the settings it accepts (`supported`).
//!
//! Edits (`image`): MLX-Serve accepts base64 input on `images/generations`, OpenAI Images and
//! Dial-launched stable-diffusion.cpp use multipart `images/edits`, Responses gets `input_image`,
//! and Gemini gets `inlineData`. Other routes refuse before any request. The source file is only
//! read.
//!
//! A downloaded image checkpoint assigned as the image model (a local path, not an endpoint) runs
//! on stable-diffusion.cpp's `sd-server`, which Dial starts for the call and stops afterwards
//! (`crate::llm::server::image`).
//!
//! Request validation, path resolution, destination preflight and mutation authority run before
//! generation. Provider errors or a later filesystem race can still fail a paid request. Returned
//! and source images are decoded with resource limits; existing files are never overwritten.

use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Context, Result, anyhow, bail, ensure};
use base64::Engine as _;
use serde_json::{Value, json};

use crate::config::image::{ImageConfig, ImageModelSettings, SIZES};
use crate::config::types::Config;
use crate::llm::images::sniff_mime;
use crate::storage::redact::redact_text;
use crate::tools::integrations::ext::{InstallProgress, Tool, ToolContext, ToolEvent};
use crate::tools::{ToolOutput, tool_schema};

mod comfyui;
mod google;
#[cfg(test)]
mod loopback;
pub(crate) mod native;
mod readiness;
pub use readiness::{image_role_readiness, verify_image_role};
mod queued;
mod selected;
pub use selected::clear_refusals;
pub const TOOL: &str = "image_gen";
const DEFAULT_SIZE: &str = "1024x1024";
const MAX_PROMPT_BYTES: usize = 4_000;
/// Largest source image an edit uploads (OpenAI's gpt-image edit limit is 50 MB).
const MAX_SOURCE_BYTES: u64 = 32 * 1024 * 1024;
const MAX_RESPONSE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_ERROR_CHARS: usize = 300;
/// The most images one call writes. A model asked for one image may still return several; each
/// is saved next to the requested output, and a larger batch is refused as unexpected.
const MAX_IMAGES: usize = 8;
/// GPT Image 2.6 is the first OpenAI family with animated GIF output (Images API and the
/// Responses image tool). Flare is the fast variant, used when no GIF-capable model was chosen.
const GIF_MODEL: &str = "gpt-image-2.6-flare";
const GIF_FRAMES: std::ops::RangeInclusive<u64> = 2..=16;
const GIF_FRAME_MS: std::ops::RangeInclusive<u64> = 20..=2000;
/// Frames decoded to validate a returned GIF; more than the API documents is refused.
const MAX_GIF_FRAMES: usize = 64;
const DESCRIPTION: &str = "Generate one image or animated GIF, or edit an existing workspace image passed as \
    `image`, through the resolved image service, independently of the main chat model's \
    image-output capability, and write it to a new workspace file. Explicit image settings/role \
    win; otherwise available configured routes are selected automatically. ChatGPT hosted-image \
    support may be unverified for the model/account; provider rejection is reported without \
    retrying another billing route. Output is PNG, JPEG, WebP or GIF, chosen by the output extension; \
    valid provider images are converted locally when needed (JPEG is lossy and drops transparency). \
    A `.gif` output asks for an animation (OpenAI GPT Image 2.6 through the Images API or the \
    Responses image tool); describe the subject, motion and loop, and optionally set frame_count \
    and frame_duration_ms. Existing files are never overwritten and the source image is only read. \
    The image is attached for vision-capable models to inspect and revise into a new file. Requires approval.";

/// Hosted session providers whose `images/generations` route returns base64 images:
/// (API host, default image model, request shape).
const PROVIDERS: &[(&str, &str, Wire)] = &[
    ("api.openai.com", "gpt-image-1.5", Wire::OpenAi),
    ("api.x.ai", "grok-imagine-image-2.0", Wire::Xai),
];

/// Registered through `integrations = ["image_gen"]`.
pub fn tools(_config: &Config) -> Vec<Arc<dyn Tool>> {
    vec![Arc::new(ImageGen)]
}

/// Offer image generation independently of the chat model, without network probes.
/// Missing automatic routes stay callable so generation can report the setup requirement.
///
/// # Errors
/// Returns failures for customized image settings, assigned roles and selected image routes.
pub fn auto_tools(config: &Config) -> Result<Vec<Arc<dyn Tool>>> {
    if !config.image.auto {
        return Ok(Vec::new());
    }
    match resolve(config) {
        Ok(_) => Ok(tools(config)),
        // The account refused ChatGPT's hosted image tool: stop offering it instead of failing.
        Err(error) if error.is::<selected::HostedImageRefused>() => Ok(Vec::new()),
        Err(error)
            if customized(&config.image)
                || config.role_selection("image").is_some()
                || config.provider.as_deref() == Some(crate::llm::chatgpt::PROVIDER) =>
        {
            Err(error)
        }
        Err(_) => Ok(tools(config)),
    }
}

/// The default file extension for the resolved route, read from local state only (no generation
/// or network probe). xAI defaults to JPEG; other routes default to PNG, converting locally if needed.
///
/// # Errors
/// Returns the same route failures generation would report.
pub fn output_extension(config: &Config) -> Result<&'static str> {
    Ok(match resolve(config)?.wire {
        Wire::Xai => "jpg",
        _ => "png",
    })
}

/// The image model the next generation would use and the settings its API accepts, read from
/// local state only (no generation or network probe). `/image settings` edits these.
pub struct ImageRoute {
    pub model: String,
    /// Short name of the image API, for display.
    pub api: &'static str,
    /// `ImageModelSettings` fields this API receives; others are kept but not sent.
    pub settings: &'static [&'static str],
    /// Whether this route can edit an existing image.
    pub edits: bool,
}

/// # Errors
/// Returns the same route failures generation would report.
pub fn current_route(config: &Config) -> Result<ImageRoute> {
    let target = resolve(config)?;
    Ok(ImageRoute {
        api: match target.wire {
            Wire::OpenAi => "OpenAI Images",
            Wire::Xai => "xAI Images",
            Wire::MlxServe if launched_by_dial(&target) => "MLX-Serve (started by Dial)",
            Wire::MlxServe => "MLX-Serve",
            Wire::SdCpp => "stable-diffusion.cpp (started by Dial)",
            Wire::Responses => "Responses image tool",
            Wire::ChatCompletions => "Chat image output",
            Wire::Gemini => "Gemini native image",
            Wire::Imagen => "Imagen prediction",
            Wire::BlackForestLabs => "Black Forest Labs",
            Wire::ComfyUi => "ComfyUI workflow",
            Wire::Fal => "fal queue",
            Wire::Replicate => "Replicate prediction",
        },
        settings: supported(target.wire, &target.model),
        edits: edit_unsupported(&target).is_none(),
        model: target.model,
    })
}

/// Why `target` cannot edit an existing image, when it cannot.
fn edit_unsupported(target: &Target) -> Option<String> {
    match target.wire {
        Wire::MlxServe | Wire::SdCpp | Wire::Responses | Wire::Gemini => None,
        Wire::OpenAi if target.model.starts_with("dall-e-3") => Some(format!(
            "{} cannot edit images; use gpt-image-1 or dall-e-2",
            target.model
        )),
        Wire::OpenAi => None,
        Wire::Xai
        | Wire::ChatCompletions
        | Wire::Imagen
        | Wire::BlackForestLabs
        | Wire::ComfyUi
        | Wire::Fal
        | Wire::Replicate => Some(format!(
            "image edits are not supported on {}'s image route; use an OpenAI Images, MLX-Serve, local checkpoint, Gemini or Responses image model",
            target.model
        )),
    }
}

/// Per-model settings each image API accepts. `size` is the default for calls that omit it.
fn supported(wire: Wire, model: &str) -> &'static [&'static str] {
    match wire {
        Wire::MlxServe => &["size", "steps", "seed", "strength", "loras", "cond_weights"],
        Wire::SdCpp => &["size", "steps", "seed"],
        Wire::OpenAi if model.starts_with("dall-e") => &["size", "quality"],
        Wire::OpenAi | Wire::Responses => &["size", "quality", "background", "moderation"],
        Wire::Xai | Wire::ChatCompletions => &["size"],
        Wire::Gemini | Wire::Imagen => &["size"],
        Wire::BlackForestLabs if model.starts_with("flux-2-") => &["size", "seed"],
        Wire::BlackForestLabs => &["seed"],
        Wire::Fal | Wire::Replicate => &["seed", "input"],
        Wire::ComfyUi => &["comfyui"],
    }
}

/// Adds the target's per-model settings that its API accepts (except `size`, which the request
/// carries) to a request object: the body, or the Responses image tool. `strength` applies only
/// to edits.
fn apply_settings(target: &Target, object: &mut Value, edit: bool) {
    let settings = &target.settings;
    for name in supported(target.wire, &target.model) {
        let value = match *name {
            "steps" => settings.steps.map(Value::from),
            "seed" => settings.seed.map(Value::from),
            "strength" => settings.strength.filter(|_| edit).map(Value::from),
            "quality" => settings.quality.clone().map(Value::from),
            "background" => settings.background.clone().map(Value::from),
            "moderation" => settings.moderation.clone().map(Value::from),
            "loras" if !settings.loras.is_empty() => {
                object["lora_paths"] = settings
                    .loras
                    .iter()
                    .map(|lora| {
                        crate::config::image::lora_path(&lora.path)
                            .to_string_lossy()
                            .into_owned()
                    })
                    .collect();
                object["lora_scales"] = settings.loras.iter().map(|lora| lora.scale).collect();
                None
            }
            "cond_weights" if !settings.cond_weights.is_empty() => {
                object["cond_weights"] = settings.cond_weights.iter().copied().collect();
                None
            }
            _ => None,
        };
        if let Some(value) = value {
            object[*name] = value;
        }
    }
}

/// The configured default size, when the target's API accepts one from the settings.
fn configured_size(target: &Target) -> Option<&'static str> {
    if !supported(target.wire, &target.model).contains(&"size") {
        return None;
    }
    let size = target.settings.size.as_deref()?;
    SIZES.iter().copied().find(|known| *known == size)
}

/// Whether the user changed the image endpoint, model or key variable from the defaults.
fn customized(image: &ImageConfig) -> bool {
    let defaults = ImageConfig::default();
    image.base_url != defaults.base_url
        || image.model != defaults.model
        || image.api.is_some()
        || image.api_key_env.is_some()
}

/// Request body shape of an `images/generations` endpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Wire {
    /// OpenAI: `size`; DALL·E models need `response_format`, gpt-image models reject it.
    OpenAi,
    /// xAI: `aspect_ratio` instead of `size`, and `response_format` for base64 data.
    Xai,
    /// Native MLX-Serve Images API, returning PNG only.
    MlxServe,
    /// A local checkpoint served by a Dial-launched stable-diffusion.cpp `sd-server` (OpenAI
    /// Images shape; steps and seed travel in its `<sd_cpp_extra_args>` prompt extension).
    SdCpp,
    Responses,
    ChatCompletions,
    Gemini,
    Imagen,
    BlackForestLabs,
    ComfyUi,
    Fal,
    Replicate,
}

impl Wire {
    fn of(base_url: &str) -> Self {
        host(base_url)
            .and_then(|host| PROVIDERS.iter().find(|(known, _, _)| *known == host))
            .map_or(Self::OpenAi, |(_, _, wire)| *wire)
    }

    fn configured(api: crate::llm::profiles::ImageGenerationApi, base_url: &str) -> Result<Self> {
        use crate::llm::profiles::ImageGenerationApi as Api;
        Ok(match api {
            Api::Images => Self::of(base_url),
            Api::MlxServe => Self::MlxServe,
            Api::Responses => Self::Responses,
            Api::ChatCompletions => Self::ChatCompletions,
            Api::Gemini => Self::Gemini,
            Api::Imagen => Self::Imagen,
            Api::BlackForestLabs => Self::BlackForestLabs,
            Api::ComfyUi => Self::ComfyUi,
            Api::Fal => Self::Fal,
            Api::Replicate => Self::Replicate,
            Api::Disabled => bail!("image generation is explicitly disabled"),
        })
    }

    fn image_api(self) -> Option<crate::llm::profiles::ImageGenerationApi> {
        use crate::llm::profiles::ImageGenerationApi as Api;
        Some(match self {
            Self::OpenAi | Self::Xai => Api::Images,
            Self::MlxServe => Api::MlxServe,
            Self::SdCpp => return None,
            Self::Responses => Api::Responses,
            Self::ChatCompletions => Api::ChatCompletions,
            Self::Gemini => Api::Gemini,
            Self::Imagen => Api::Imagen,
            Self::BlackForestLabs => Api::BlackForestLabs,
            Self::ComfyUi => Api::ComfyUi,
            Self::Fal => Api::Fal,
            Self::Replicate => Api::Replicate,
        })
    }
}

fn host(url: &str) -> Option<String> {
    url.parse::<ureq::http::Uri>()
        .ok()?
        .host()
        .map(str::to_ascii_lowercase)
}

/// The placeholder address of a route whose server Dial starts for the call (a downloaded
/// checkpoint on stable-diffusion.cpp, or an MLX image pack on MLX-Serve). The started server's
/// address replaces it before any request.
const LAUNCHED_BY_DIAL: &str = "http://127.0.0.1";

/// Whether Dial starts this route's server for each call.
fn launched_by_dial(target: &Target) -> bool {
    target.wire == Wire::SdCpp
        || (target.wire == Wire::MlxServe && target.base_url == LAUNCHED_BY_DIAL)
}

/// The endpoint, model and key one generation uses. No `Debug`: it holds the key.
struct Target {
    base_url: String,
    model: String,
    wire: Wire,
    key: String,
    account_id: Option<String>,
    headers: Vec<crate::llm::model_config::RequestHeader>,
    /// `[image.models.*]` settings for `model`; empty when none are configured.
    settings: ImageModelSettings,
}

/// The resolved route with its per-model settings attached.
fn resolve(config: &Config) -> Result<Target> {
    let mut target = route(config)?;
    native::validate_base(&target.base_url)?;
    if let Some(settings) = config.image.settings_for(&target.model) {
        target.settings = settings.clone();
    }
    if target.settings != ImageModelSettings::default() {
        target.settings.validate()?;
    }
    Ok(target)
}

/// Resolves the image endpoint and its key (see the module docs for the order).
fn route(config: &Config) -> Result<Target> {
    let image = &config.image;
    let customized = customized(image);
    if customized && image.api.is_some() {
        // Native services need not expose a chat endpoint. The explicit API is authoritative.
        let wire = image.api.map_or_else(
            || Ok(Wire::of(&image.base_url)),
            |api| Wire::configured(api, &image.base_url),
        )?;
        let key = crate::llm::catalog::resolve_credential(
            &config.user_dir,
            &image.base_url,
            image.api_key_env.as_deref(),
        )?;
        ensure!(
            key.is_some() || crate::llm::is_local_url(&image.base_url),
            "no API key for image generation; save one through /providers or set image.api_key_env"
        );
        return Ok(Target {
            base_url: image.base_url.clone(),
            model: image.model.clone(),
            wire,
            key: key.unwrap_or_default(),
            account_id: None,
            headers: Vec::new(),
            settings: ImageModelSettings::default(),
        });
    }
    let mut selected_error = None;
    if !customized {
        match selected::resolve(config) {
            Ok(Some(target)) => return Ok(target),
            Err(error) if config.role_selection("image").is_some() => return Err(error),
            Err(error) => selected_error = Some(error),
            Ok(None) => {}
        }
        ensure!(
            config.role_selection("image").is_none(),
            "the assigned image model is unavailable"
        );
    }
    let session = config
        .endpoint
        .as_ref()
        .filter(|_| !customized)
        .filter(|_| provider_enabled(config, config.provider.as_deref().unwrap_or_default()))
        .and_then(|endpoint| {
            let host = host(&endpoint.base_url)?;
            let (_, model, wire) = PROVIDERS.iter().find(|(known, _, _)| *known == host)?;
            let key = credential(config, &endpoint.base_url, endpoint.api_key_env.as_deref())?;
            Some(Target {
                base_url: endpoint.base_url.clone(),
                model: (*model).to_owned(),
                wire: *wire,
                key,
                account_id: None,
                headers: Vec::new(),
                settings: ImageModelSettings::default(),
            })
        });
    if let Some(target) = session {
        return Ok(target);
    }
    if !customized && let Some(target) = configured_target(config) {
        return Ok(target);
    }
    let key = if customized || provider_enabled(config, "openai") {
        crate::llm::catalog::resolve_credential(
            &config.user_dir,
            image.base_url.trim_end_matches('/'),
            image.api_key_env.as_deref(),
        )
    } else {
        Ok(None)
    };
    let key = match key {
        Ok(Some(key)) => key,
        missing if !customized => {
            if provider_enabled(config, "xai")
                && let Some(key) = credential(config, "https://api.x.ai/v1", None)
            {
                return Ok(Target {
                    base_url: "https://api.x.ai/v1".into(),
                    model: "grok-imagine-image-2.0".into(),
                    wire: Wire::Xai,
                    key,
                    account_id: None,
                    headers: Vec::new(),
                    settings: ImageModelSettings::default(),
                });
            }
            if let Some(error) = selected_error {
                return Err(error);
            }
            missing?.context("no image generation route; assign an image role in /models or configure an image provider")?
        }
        missing => missing?.context(
            "no API key for image generation; save one through /providers or set image.api_key_env",
        )?,
    };
    Ok(Target {
        base_url: image.base_url.clone(),
        model: image.model.clone(),
        wire: Wire::of(&image.base_url),
        key,
        account_id: None,
        headers: Vec::new(),
        settings: ImageModelSettings::default(),
    })
}

/// Respect provider opt-outs before inspecting any credentials for automatic routes.
fn provider_enabled(config: &Config, provider: &str) -> bool {
    use crate::llm::{chatgpt, model_config::AuthMethod};
    config.providers.get(provider).is_none_or(|spec| {
        spec.enabled
            && if provider == chatgpt::PROVIDER {
                spec.auth != AuthMethod::ApiKey
            } else {
                spec.auth != AuthMethod::OAuth
            }
    })
}

/// Configured routes are shared by all chat models. Prefer declared image support over unknown
/// ChatGPT hosted-tool support, then use stable profile-name order. Never retry after generation.
fn configured_target(config: &Config) -> Option<Target> {
    use crate::llm::{chatgpt, profiles::ImageGenerationApi};
    for declared in [true, false] {
        for (name, profile) in &config.model_profiles {
            let api = profile.capabilities.image_generation;
            let eligible = if declared {
                api != Some(ImageGenerationApi::Disabled)
                    && (api.is_some() || profile.provider != chatgpt::PROVIDER)
            } else {
                api.is_none() && profile.provider == chatgpt::PROVIDER
            };
            if !eligible || !provider_enabled(config, &profile.provider) {
                continue;
            }
            let Ok(mut candidate) = config.with_named_model_profile(name) else {
                continue;
            };
            // A model fallback must not silently switch a session's pinned subscription account.
            if profile.provider == chatgpt::PROVIDER
                && config.provider.as_deref() == Some(chatgpt::PROVIDER)
                && let Some(endpoint) = &mut candidate.endpoint
            {
                endpoint.account_id = config.endpoint.as_ref().and_then(|e| e.account_id.clone());
            }
            if let Ok(Some(target)) = selected::resolve_current(&candidate) {
                return Some(target);
            }
        }
    }
    None
}

fn credential(config: &Config, base_url: &str, variable: Option<&str>) -> Option<String> {
    crate::llm::catalog::resolve_credential(&config.user_dir, base_url, variable)
        .ok()
        .flatten()
}

struct ImageGen;

impl Tool for ImageGen {
    fn name(&self) -> &str {
        TOOL
    }

    fn schema(&self) -> Value {
        tool_schema(
            TOOL,
            DESCRIPTION,
            json!({
                "prompt": {
                    "type": "string",
                    "description": "Image description: subject, style, composition, lighting, and any text to render."
                },
                "size": {
                    "type": "string",
                    "enum": SIZES,
                    "description": "Output size (sent as the matching aspect ratio to providers that take one). Omit it to use the image model's configured size, else 1024x1024."
                },
                "output": {
                    "type": "string",
                    "description": "Workspace-relative file to create: .png, .jpg/.jpeg, .webp, or .gif for an animation. Valid provider images are converted locally to this format when needed; JPEG is lossy and drops transparency. GIFs are never converted."
                },
                "image": {
                    "type": "string",
                    "description": "Optional workspace image (PNG, JPEG or WebP) to edit instead of generating from scratch, or to guide a GIF animation. It is only read; the result goes to output."
                },
                "frame_count": {
                    "type": "integer",
                    "minimum": 2,
                    "maximum": 16,
                    "description": "GIF output only: number of animation frames (provider default 9)."
                },
                "frame_duration_ms": {
                    "type": "integer",
                    "minimum": 20,
                    "maximum": 2000,
                    "description": "GIF output only: milliseconds per frame, rounded to 10 (provider default 200)."
                }
            }),
            &["prompt", "output"],
        )
    }

    /// A route that cannot resolve from local state (no key, explicitly disabled, invalid settings)
    /// is a known blocker; a resolved route is still unverified until the provider answers.
    fn readiness(&self, config: &Config) -> crate::tools::surface::catalog::Readiness {
        match resolve(config) {
            Ok(_) => crate::tools::surface::catalog::Readiness::ApprovalRequired {
                reason: "image generation is billed by the provider and requires approval".into(),
            },
            Err(error) => crate::tools::surface::catalog::Readiness::MissingPrerequisite {
                reason: format!("no usable image route: {error:#}; run /image to configure one"),
            },
        }
    }

    fn needs_approval(&self, _args: &Value) -> bool {
        true
    }

    fn call(&self, ctx: &ToolContext, args: &Value) -> ToolOutput {
        self.execute(
            ctx,
            args,
            Arc::new(std::sync::atomic::AtomicBool::new(false)),
            InstallProgress {
                name: TOOL,
                emit: &|_| {},
            },
        )
    }

    fn call_streaming(
        &self,
        ctx: &ToolContext,
        args: &Value,
        on_event: &(dyn Fn(ToolEvent) + Sync),
        cancel: &std::sync::atomic::AtomicBool,
    ) -> ToolOutput {
        native::with_cancel(cancel, |cancel| {
            self.execute(
                ctx,
                args,
                cancel,
                InstallProgress {
                    name: TOOL,
                    emit: on_event,
                },
            )
        })
    }
}

impl ImageGen {
    fn execute(
        &self,
        ctx: &ToolContext,
        args: &Value,
        cancel: Arc<std::sync::atomic::AtomicBool>,
        progress: InstallProgress<'_>,
    ) -> ToolOutput {
        let mut submitted = false;
        match generate(ctx, args, cancel, progress, &mut submitted) {
            Ok(written) => {
                let similarity = crate::tools::vision::search::prompt_similarity_line(
                    ctx.config,
                    args["prompt"].as_str().unwrap_or_default(),
                    &written.files[0].path,
                );
                let edited = written
                    .source
                    .as_ref()
                    .map(|source| format!(", edited from {source}"))
                    .unwrap_or_default();
                let summary = match written.files.as_slice() {
                    [only] => format!(
                        "Wrote {} {} ({} bytes) from {} to {}{edited}.",
                        written.format.name(),
                        only.frames.map_or_else(
                            || "image".to_owned(),
                            |n| format!("animation, {n} frames,")
                        ),
                        only.bytes,
                        written.model,
                        only.relative,
                    ),
                    files => format!(
                        "Wrote {} {} {} from {} (the model returned more than one){edited}: {}.",
                        files.len(),
                        written.format.name(),
                        if files.iter().any(|file| file.frames.is_some()) {
                            "animations"
                        } else {
                            "images"
                        },
                        written.model,
                        files
                            .iter()
                            .map(|file| format!(
                                "{} ({} bytes{})",
                                file.relative,
                                file.bytes,
                                file.frames
                                    .map(|n| format!(", {n} frames"))
                                    .unwrap_or_default()
                            ))
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                };
                ToolOutput::ok(format!(
                    "{summary}{}",
                    similarity
                        .map(|line| format!("\n{line}"))
                        .unwrap_or_default()
                ))
                .with_changes(written.files.into_iter().map(|file| file.path))
            }
            Err(error) => {
                use crate::runtime::execution::Effects;
                ToolOutput::err(format!("{error:#}")).with_effects(if submitted {
                    Effects::Unknown
                } else {
                    Effects::None
                })
            }
        }
    }
}

#[derive(Debug)]
struct Request<'a> {
    prompt: &'a str,
    size: &'static str,
    output: &'a str,
    /// The image to edit; `None` generates from the prompt alone.
    source: Option<Source>,
    /// Set when the output is a `.gif`: an animation request.
    animation: Option<Animation>,
}

/// Animated GIF controls; `None` leaves the provider default.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct Animation {
    frame_count: Option<u64>,
    frame_duration_ms: Option<u64>,
}

impl Animation {
    /// Adds `output_format: gif` and the chosen frame controls to a request or tool object.
    fn apply(self, object: &mut Value) {
        object["output_format"] = json!("gif");
        if let Some(count) = self.frame_count {
            object["frame_count"] = json!(count);
        }
        if let Some(duration) = self.frame_duration_ms {
            object["frame_duration_ms"] = json!(duration);
        }
    }
}

/// A workspace image an edit starts from.
struct Source {
    relative: String,
    bytes: Vec<u8>,
    format: Format,
}

impl std::fmt::Debug for Source {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Source")
            .field("relative", &self.relative)
            .field("format", &self.format)
            .field("bytes", &self.bytes.len())
            .finish()
    }
}

impl Source {
    fn base64(&self) -> String {
        base64::engine::general_purpose::STANDARD.encode(&self.bytes)
    }

    fn data_url(&self) -> String {
        format!("data:{};base64,{}", self.format.mime(), self.base64())
    }
}

/// The `image` argument: the workspace path of the image to edit, if any.
fn source_arg(args: &Value) -> Result<Option<&str>> {
    match args.get("image").filter(|value| !value.is_null()) {
        None => Ok(None),
        Some(value) => value
            .as_str()
            .map(str::trim)
            .filter(|path| !path.is_empty())
            .map(Some)
            .ok_or_else(|| anyhow!("image_gen image must be a workspace image path")),
    }
}

/// Reads and checks the source image without following a final symlink.
fn read_source(ctx: &ToolContext, relative: &str) -> Result<Source> {
    let path = ctx
        .workspace
        .resolve(relative)
        .map_err(|error| anyhow!(error))?;
    let file = crate::tools::edit::edit_transaction::open_read(ctx.workspace, &path)
        .map_err(|error| anyhow!("reading source image {relative}: {error}"))?;
    let mut bytes = Vec::new();
    file.take(MAX_SOURCE_BYTES + 1)
        .read_to_end(&mut bytes)
        .with_context(|| format!("reading source image {relative}"))?;
    ensure!(
        bytes.len() as u64 <= MAX_SOURCE_BYTES,
        "source image {relative} is larger than {} MiB",
        MAX_SOURCE_BYTES / (1024 * 1024)
    );
    let format = Format::detect(&bytes)
        .filter(|format| *format != Format::Gif)
        .ok_or_else(|| anyhow!("source image {relative} is not a PNG, JPEG, or WebP file"))?;
    decode_bounded(&bytes).with_context(|| format!("decoding source image {relative}"))?;
    Ok(Source {
        relative: relative.to_owned(),
        bytes,
        format,
    })
}

/// Decodes an image fully under dimension and allocation limits.
fn decode_bounded(bytes: &[u8]) -> Result<image::DynamicImage> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .context("detecting image format")?;
    reader.limits(decode_limits());
    reader.decode().context("decoding image")
}

fn decode_limits() -> image::Limits {
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(16_384);
    limits.max_image_height = Some(16_384);
    limits.max_alloc = Some(512 * 1024 * 1024);
    limits
}

fn parse_request(args: &Value) -> Result<Request<'_>> {
    let prompt = args["prompt"].as_str().map_or("", str::trim);
    ensure!(!prompt.is_empty(), "image_gen requires a non-empty prompt");
    ensure!(
        prompt.len() <= MAX_PROMPT_BYTES,
        "image_gen prompt exceeds {MAX_PROMPT_BYTES} bytes"
    );
    let size = match args.get("size").filter(|value| !value.is_null()) {
        None => DEFAULT_SIZE,
        Some(value) => {
            let requested = value
                .as_str()
                .ok_or_else(|| anyhow!("image_gen size must be a string"))?;
            SIZES
                .iter()
                .copied()
                .find(|size| *size == requested)
                .ok_or_else(|| anyhow!("image_gen size must be one of {}", SIZES.join(", ")))?
        }
    };
    let output = args["output"].as_str().map_or("", str::trim);
    ensure!(!output.is_empty(), "image_gen requires an output path");
    let gif = std::path::Path::new(output)
        .extension()
        .and_then(|value| value.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("gif"));
    let frame_arg = |name: &str, range: std::ops::RangeInclusive<u64>| -> Result<Option<u64>> {
        let Some(value) = args.get(name).filter(|value| !value.is_null()) else {
            return Ok(None);
        };
        ensure!(gif, "image_gen {name} applies only to .gif output");
        let value = value
            .as_u64()
            .filter(|value| range.contains(value))
            .ok_or_else(|| {
                anyhow!(
                    "image_gen {name} must be an integer from {} to {}",
                    range.start(),
                    range.end()
                )
            })?;
        Ok(Some(value))
    };
    let frame_count = frame_arg("frame_count", GIF_FRAMES)?;
    let frame_duration_ms = frame_arg("frame_duration_ms", GIF_FRAME_MS)?;
    Ok(Request {
        prompt,
        size,
        output,
        source: None,
        animation: gif.then_some(Animation {
            frame_count,
            frame_duration_ms,
        }),
    })
}

/// Whether `model` returns animated GIFs (GPT Image 2.6 and its snapshots).
fn supports_gif(model: &str) -> bool {
    model.starts_with("gpt-image-2.6")
}

/// Points `target` at a GIF-capable model before any request. The Responses image tool names
/// [`GIF_MODEL`] in its request; OpenAI Images keeps a chosen 2.6 model and replaces only the
/// built-in default. Every other route, or a chosen non-GIF model, is refused before spending quota.
fn prepare_gif(config: &Config, target: &mut Target) -> Result<()> {
    match target.wire {
        Wire::Responses => Ok(()),
        Wire::OpenAi if supports_gif(&target.model) => Ok(()),
        Wire::OpenAi
            if !customized(&config.image)
                && config.role_selection("image").is_none()
                && target.model == ImageConfig::default().model =>
        {
            target.model = GIF_MODEL.to_owned();
            target.settings = config
                .image
                .settings_for(GIF_MODEL)
                .cloned()
                .unwrap_or_default();
            if target.settings != ImageModelSettings::default() {
                target.settings.validate()?;
            }
            Ok(())
        }
        Wire::OpenAi => bail!(
            "{} cannot produce animated GIFs; choose gpt-image-2.6-flare or gpt-image-2.6-sunburst as the image model",
            target.model
        ),
        _ => bail!(
            "animated GIF output needs OpenAI GPT Image 2.6 through the Images API or the Responses image tool; {}'s image route cannot produce one",
            target.model
        ),
    }
}

/// Counts the frames of a returned GIF, decoding each under the same limits as still images.
fn gif_frames(bytes: &[u8]) -> Result<usize> {
    use image::{AnimationDecoder, ImageDecoder};
    let mut decoder = image::codecs::gif::GifDecoder::new(std::io::Cursor::new(bytes))
        .context("decoding generated GIF")?;
    decoder
        .set_limits(decode_limits())
        .context("decoding generated GIF")?;
    let mut count = 0;
    for frame in decoder.into_frames().take(MAX_GIF_FRAMES + 1) {
        frame.context("decoding generated GIF frame")?;
        count += 1;
    }
    ensure!(count > 0, "image API returned a GIF without frames");
    ensure!(
        count <= MAX_GIF_FRAMES,
        "image API returned a GIF with more than {MAX_GIF_FRAMES} frames"
    );
    Ok(count)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Format {
    Png,
    Jpeg,
    Webp,
    Gif,
}

impl Format {
    fn detect(bytes: &[u8]) -> Option<Self> {
        let mime = sniff_mime(bytes)?;
        [Self::Png, Self::Jpeg, Self::Webp, Self::Gif]
            .into_iter()
            .find(|format| format.mime() == mime)
    }

    fn name(self) -> &'static str {
        match self {
            Self::Png => "PNG",
            Self::Jpeg => "JPEG",
            Self::Webp => "WebP",
            Self::Gif => "GIF",
        }
    }

    fn extensions(self) -> &'static [&'static str] {
        match self {
            Self::Png => &["png"],
            Self::Jpeg => &["jpg", "jpeg"],
            Self::Webp => &["webp"],
            Self::Gif => &["gif"],
        }
    }

    fn mime(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
            Self::Webp => "image/webp",
            Self::Gif => "image/gif",
        }
    }
}

impl From<Format> for image::ImageFormat {
    fn from(format: Format) -> Self {
        match format {
            Format::Png => Self::Png,
            Format::Jpeg => Self::Jpeg,
            Format::Webp => Self::WebP,
            Format::Gif => Self::Gif,
        }
    }
}

/// One image file `generate` published.
struct WrittenFile {
    relative: String,
    path: PathBuf,
    bytes: u64,
    /// Frame count of an animated GIF.
    frames: Option<usize>,
}

/// Everything one call published: the requested output first, then any further images the model
/// returned, in the provider's order.
struct Written {
    files: Vec<WrittenFile>,
    format: Format,
    model: String,
    source: Option<String>,
}

/// Downloaded checkpoints run on stable-diffusion.cpp's `sd-server`. When none is installed, ask
/// once and install the pinned, checksum-verified build into Dial's own folder (`/setup sd-cpp`).
fn ensure_sd_server(
    ctx: &ToolContext,
    cancel: &std::sync::atomic::AtomicBool,
    progress: InstallProgress<'_>,
) -> Result<()> {
    if crate::llm::local_format::sd_server().is_some() {
        return Ok(());
    }
    let asked = ctx.confirm.is_some_and(|confirm| {
        confirm("Local image models run on stable-diffusion.cpp, which is not installed. Install it now? Dial downloads a pinned, checksum-verified build into its own folder (no admin rights).")
    });
    ensure!(asked, "{}", crate::llm::server::image::MISSING_RUNTIME);
    let layout = crate::config::paths::Layout::discover(ctx.workspace.root())
        .context("finding Dial's folders to install stable-diffusion.cpp")?;
    crate::setup::deps::run::install_and_save(
        &layout,
        "sd-cpp",
        cancel,
        &mut progress.lines("sd-cpp"),
    )?;
    ensure!(
        crate::llm::local_format::sd_server().is_some(),
        "stable-diffusion.cpp was installed but its sd-server was not found; {}",
        crate::llm::server::image::MISSING_RUNTIME
    );
    Ok(())
}

/// MLX image packs run on MLX-Serve. When none is installed, install the pinned,
/// checksum-verified build into Dial's own folder (`/setup mlx-serve`) without asking: choosing an
/// MLX image model is the request to run it, and the download stays inside Dial's tools folder.
fn ensure_mlx_serve(
    ctx: &ToolContext,
    cancel: &std::sync::atomic::AtomicBool,
    progress: InstallProgress<'_>,
) -> Result<()> {
    if crate::llm::local_format::mlx_serve().is_some() {
        return Ok(());
    }
    ensure!(
        crate::llm::server::image::mlx_serve_supported(),
        "MLX image packs run on MLX-Serve, which needs macOS with Apple Silicon"
    );
    let layout = crate::config::paths::Layout::discover(ctx.workspace.root())
        .context("finding Dial's folders to install MLX-Serve")?;
    crate::setup::deps::run::install_and_save(
        &layout,
        "mlx-serve",
        cancel,
        &mut progress.lines("mlx-serve"),
    )
    .context("installing MLX-Serve")?;
    ensure!(
        crate::llm::local_format::mlx_serve().is_some(),
        "MLX-Serve was installed but its mlx-serve was not found; {}",
        crate::llm::server::image::MISSING_MLX_SERVE
    );
    Ok(())
}

/// Launch the already-resolved local route. Installation is a separate tool-only operation.
fn start_local_route(
    target: &mut Target,
    timeout: u64,
    cancel: Arc<std::sync::atomic::AtomicBool>,
) -> Result<Option<crate::llm::server::image::ImageServer>> {
    use crate::llm::server::image::ImageServer;
    if !launched_by_dial(target) {
        return Ok(None);
    }
    let model = std::path::Path::new(&target.model);
    let server = if target.wire == Wire::MlxServe {
        ImageServer::start_mlx_serve(model, timeout, cancel)?
    } else {
        ImageServer::start(model, timeout, cancel)?
    };
    target.base_url = server.base_url().to_owned();
    if let Some(id) = server.model() {
        target.model = id.to_owned();
    }
    Ok(Some(server))
}

fn generate(
    ctx: &ToolContext,
    args: &Value,
    cancel: Arc<std::sync::atomic::AtomicBool>,
    progress: InstallProgress<'_>,
    submitted: &mut bool,
) -> Result<Written> {
    ensure!(
        !cancel.load(std::sync::atomic::Ordering::SeqCst),
        "image generation interrupted"
    );
    let mut request = parse_request(args)?;
    let path = ctx
        .workspace
        .resolve(request.output)
        .map_err(|error| anyhow!(error))?;
    ensure!(
        !path.exists(),
        "{} already exists; image_gen never overwrites files",
        request.output
    );
    ctx.authorize_mutation(TOOL, std::slice::from_ref(&path), false)
        .map_err(|error| anyhow!(error))?;

    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    let format = [Format::Png, Format::Jpeg, Format::Webp, Format::Gif]
        .into_iter()
        .find(|format| format.extensions().contains(&extension.as_str()))
        .context("image_gen output extension must be .png, .jpg/.jpeg, .webp, or .gif")?;
    let mut target = resolve(ctx.config)?;
    if request.animation.is_some() {
        prepare_gif(ctx.config, &mut target)?;
    }
    if let Some(source) = source_arg(args)? {
        if let Some(reason) = edit_unsupported(&target) {
            bail!("{reason}");
        }
        request.source = Some(read_source(ctx, source)?);
    }
    // An explicit size wins; otherwise the model's configured default replaces the built-in one,
    // and edits keep the source's shape. GIF frames default to `auto`, which keeps the whole
    // animation inside the provider's pixel budget.
    if args.get("size").is_none_or(Value::is_null) {
        if request.animation.is_some() {
            request.size = "auto";
        } else if let Some(size) = configured_size(&target) {
            request.size = size;
        } else if request.source.is_some()
            || !supported(target.wire, &target.model).contains(&"size")
        {
            request.size = "auto";
        }
    }
    if launched_by_dial(&target) {
        if target.wire == Wire::MlxServe {
            ensure_mlx_serve(ctx, &cancel, progress)?;
        } else {
            ensure_sd_server(ctx, &cancel, progress)?;
        }
        progress.phase("Starting local image server…");
    }
    let _server = start_local_route(&mut target, ctx.config.image.timeout_secs, cancel.clone())?;
    let parent = path
        .parent()
        .ok_or_else(|| anyhow!("output has no parent directory"))?
        .to_path_buf();
    // Stage in the destination directory before spending quota; RAII removes it on every error.
    let mut first = Some(
        tempfile::NamedTempFile::new_in(&parent)
            .with_context(|| format!("preparing image destination {}", request.output))?,
    );
    let client = native::Client::new(&target, ctx.config, cancel);
    client.check()?;
    // A failed response or local publish cannot establish that the provider did not generate,
    // charge for the request, or leave remote work running.
    *submitted = true;
    let images = request_image(&target, ctx.config, &request, &client)
        .map_err(|error| client.redact(error))?;
    ensure!(!images.is_empty(), "image API returned no image");
    ensure!(
        images.len() <= MAX_IMAGES,
        "image API returned {} images; image_gen writes at most {MAX_IMAGES}",
        images.len()
    );
    let extras = extra_outputs(ctx, request.output, &path, images.len() - 1)?;
    if !extras.is_empty() {
        let paths: Vec<PathBuf> = extras.iter().map(|(_, path)| path.clone()).collect();
        ctx.authorize_mutation(TOOL, &paths, false)
            .map_err(|error| anyhow!(error))?;
    }
    let destinations = std::iter::once((request.output.to_owned(), path)).chain(extras);
    let mut staged = Vec::with_capacity(images.len());
    for (bytes, (relative, path)) in images.iter().zip(destinations) {
        let mut file = match first.take() {
            Some(file) => file,
            None => tempfile::NamedTempFile::new_in(&parent)
                .with_context(|| format!("preparing image destination {relative}"))?,
        };
        let frames = encode_image(bytes, format, &mut file)
            .with_context(|| format!("writing {relative}"))?;
        let written_bytes = file.as_file().metadata()?.len();
        ensure!(
            written_bytes <= MAX_RESPONSE_BYTES,
            "generated image output exceeds {} MiB",
            MAX_RESPONSE_BYTES / (1024 * 1024)
        );
        staged.push((
            file,
            WrittenFile {
                relative,
                path,
                bytes: written_bytes,
                frames,
            },
        ));
    }
    client.check()?;
    crate::tools::exec::execution::before_commit().map_err(|error| anyhow!(error))?;
    let mut files = Vec::with_capacity(staged.len());
    for (file, written) in staged {
        file.persist_noclobber(&written.path)
            .with_context(|| format!("publishing {} without overwriting", written.relative))?;
        files.push(written);
    }
    // A base64 payload alone (or a successful edit) does not establish text-to-image capability.
    if request.source.is_none()
        && !customized(&ctx.config.image)
        && let Some(api) = target.wire.image_api()
    {
        let mut selection = ctx.config.for_role("image").selection();
        if selection.model == target.model {
            if selection.account_id.is_none() {
                selection.account_id = target.account_id.clone();
            }
            let _ = crate::llm::catalog::image_capabilities::record_verified(
                &ctx.config.user_dir,
                &selection,
                api,
            );
        }
    }
    Ok(Written {
        files,
        format,
        model: target.model,
        source: request.source.map(|source| source.relative),
    })
}

/// Writes one returned image to `file` in the requested `format`; returns the GIF frame count.
fn encode_image(
    bytes: &[u8],
    format: Format,
    file: &mut tempfile::NamedTempFile,
) -> Result<Option<usize>> {
    let native_format = Format::detect(bytes)
        .ok_or_else(|| anyhow!("image API returned data that is not PNG, JPEG, WebP, or GIF"))?;
    if format == Format::Gif || native_format == Format::Gif {
        // Animations are never synthesized from a still image, nor flattened into one.
        ensure!(
            native_format == format,
            "image API returned {} data for a {} request",
            native_format.name(),
            format.name()
        );
        let frames = gif_frames(bytes)?;
        file.write_all(bytes)?;
        return Ok(Some(frames));
    }
    if native_format == format {
        decode_bounded(bytes).context("decoding generated image")?;
        file.write_all(bytes)?;
        return Ok(None);
    }
    let decoded = decode_bounded(bytes).context("decoding generated image")?;
    // JPEG cannot encode alpha; the caller chose that loss of transparency via the extension.
    let decoded = if format == Format::Jpeg {
        image::DynamicImage::ImageRgb8(decoded.into_rgb8())
    } else {
        decoded
    };
    decoded
        .write_to(file.as_file_mut(), format.into())
        .with_context(|| format!("converting generated image to {}", format.name()))?;
    Ok(None)
}

/// Workspace-relative names for `count` further images beside `output`: `name-2.ext`,
/// `name-3.ext` and so on, skipping names that already exist so nothing is overwritten.
fn extra_outputs(
    ctx: &ToolContext,
    output: &str,
    primary: &std::path::Path,
    count: usize,
) -> Result<Vec<(String, PathBuf)>> {
    let split = output.rfind(['/', '\\']).map_or(0, |index| index + 1);
    let (directory, name) = output.split_at(split);
    let (stem, extension) = name
        .rsplit_once('.')
        .context("image_gen output has no extension")?;
    let mut chosen = Vec::with_capacity(count);
    let mut number = 2;
    while chosen.len() < count {
        ensure!(
            number < 1000,
            "no free file name for the extra images beside {output}"
        );
        let relative = format!("{directory}{stem}-{number}.{extension}");
        number += 1;
        let path = ctx
            .workspace
            .resolve(&relative)
            .map_err(|error| anyhow!(error))?;
        if !path.exists() && path != primary {
            chosen.push((relative, path));
        }
    }
    Ok(chosen)
}

fn request_body(target: &Target, request: &Request) -> Value {
    let mut body = json!({
        "model": target.model,
        "prompt": request.prompt,
        "n": 1,
    });
    match target.wire {
        Wire::SdCpp => {
            body["model"] = json!(crate::llm::server::image::REQUEST_MODEL);
            body["prompt"] = json!(sd_cpp_prompt(target, request.prompt));
            if request.size != "auto" {
                body["size"] = json!(request.size);
            }
            if request.source.is_none() {
                body["output_format"] = json!("png");
            }
        }
        Wire::OpenAi | Wire::MlxServe => {
            // MLX-Serve edits size the result from the source unless a size was chosen.
            if !(target.wire == Wire::MlxServe
                && request.source.is_some()
                && request.size == "auto")
            {
                body["size"] = json!(request.size);
            }
            // DALL·E models default to hosted URLs; gpt-image models always return base64 and
            // reject this field.
            if target.model.starts_with("dall-e") {
                body["response_format"] = json!("b64_json");
            }
            if target.wire == Wire::MlxServe
                && let Some(source) = &request.source
            {
                body["image"] = json!(source.base64());
            }
            apply_settings(target, &mut body, request.source.is_some());
            if let Some(animation) = request.animation {
                animation.apply(&mut body);
            }
        }
        Wire::Xai => {
            body["aspect_ratio"] = json!(match request.size {
                "1536x1024" => "3:2",
                "1024x1536" => "2:3",
                "auto" => "auto",
                _ => "1:1",
            });
            body["response_format"] = json!("b64_json");
        }
        Wire::Responses | Wire::ChatCompletions => {
            return selected::body(target, request);
        }
        Wire::Gemini
        | Wire::Imagen
        | Wire::BlackForestLabs
        | Wire::ComfyUi
        | Wire::Fal
        | Wire::Replicate => unreachable!("native image services own their request bodies"),
    }
    body
}

/// The prompt with configured steps and seed in stable-diffusion.cpp's prompt extension, which
/// its OpenAI-compatible routes read and strip before generating.
fn sd_cpp_prompt(target: &Target, prompt: &str) -> String {
    let mut extra = serde_json::Map::new();
    if let Some(steps) = target.settings.steps {
        extra.insert("sample_params".into(), json!({ "sample_steps": steps }));
    }
    if let Some(seed) = target.settings.seed {
        extra.insert("seed".into(), json!(seed));
    }
    if extra.is_empty() {
        prompt.to_owned()
    } else {
        format!(
            "{prompt} <sd_cpp_extra_args>{}</sd_cpp_extra_args>",
            Value::Object(extra)
        )
    }
}

fn request_image(
    target: &Target,
    config: &Config,
    request: &Request,
    client: &native::Client<'_>,
) -> Result<Vec<Vec<u8>>> {
    match target.wire {
        Wire::Gemini | Wire::Imagen => return google::request(client, target, request),
        Wire::BlackForestLabs | Wire::Fal | Wire::Replicate => {
            return queued::request(client, target, request);
        }
        Wire::ComfyUi => return comfyui::request(client, target, request),
        _ => {}
    }
    if target.wire == Wire::Responses {
        return selected::responses(target, config, request, client.cancel_flag());
    }
    let base = target.base_url.trim_end_matches('/');
    let edit = match (target.wire, &request.source) {
        (Wire::OpenAi | Wire::SdCpp, Some(source)) => Some(source),
        _ => None,
    };
    let path = match (target.wire, edit) {
        (Wire::ChatCompletions, _) => "chat/completions",
        (_, Some(_)) => "images/edits",
        _ => "images/generations",
    };
    let headers = crate::llm::model_config::resolve_headers(&target.headers)?;
    let agent = client.agent()?;
    let mut builder = agent.post(&format!("{base}/{path}"));
    if !target.key.is_empty() {
        builder = builder.header("authorization", format!("Bearer {}", target.key));
    }
    for (name, value) in headers.pairs() {
        builder = builder.header(name, value);
    }
    let body = request_body(target, request);
    let sent = match edit {
        Some(source) => {
            let boundary = format!("dial-image-{:016x}", rand::random::<u64>());
            builder
                .header(
                    "content-type",
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .send(&multipart(&boundary, &body, source)[..])
        }
        None => builder.send_json(body),
    };
    let mut response = sent.map_err(|error| {
        headers.redact(
            client
                .transport(error)
                .context("requesting image generation"),
        )
    })?;
    let status = response.status().as_u16();
    let raw = response
        .body_mut()
        .with_config()
        .limit(MAX_RESPONSE_BYTES)
        .read_to_vec()
        .context("reading image generation response")?;
    if target.wire == Wire::ChatCompletions && (200..300).contains(&status) {
        return selected::chat_image(
            &serde_json::from_slice(&raw).context("invalid image chat response")?,
        );
    }
    parse_response(status, &raw).map_err(|error| headers.redact(error))
}

/// The `images/edits` form: every body field as text, then the source image as the `image` part.
fn multipart(boundary: &str, body: &Value, source: &Source) -> Vec<u8> {
    let mut out = Vec::with_capacity(source.bytes.len() + 1024);
    for (name, value) in body.as_object().into_iter().flatten() {
        let text = value
            .as_str()
            .map_or_else(|| value.to_string(), str::to_owned);
        out.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{text}\r\n"
            )
            .as_bytes(),
        );
    }
    out.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"image\"; filename=\"source.{}\"\r\nContent-Type: {}\r\n\r\n",
            source.format.extensions()[0],
            source.format.mime()
        )
        .as_bytes(),
    );
    out.extend_from_slice(&source.bytes);
    out.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    out
}

fn parse_response(status: u16, raw: &[u8]) -> Result<Vec<Vec<u8>>> {
    let value: Value = serde_json::from_slice(raw).unwrap_or(Value::Null);
    if !(200..300).contains(&status) {
        let detail = value["error"]["message"]
            .as_str()
            .map(|message| {
                let clipped: String = message.chars().take(MAX_ERROR_CHARS).collect();
                format!(": {}", redact_text(&clipped))
            })
            .unwrap_or_default();
        bail!("image API failed (HTTP {status}){detail}");
    }
    let data = value["data"]
        .as_array()
        .filter(|data| !data.is_empty())
        .ok_or_else(|| anyhow!("image API response contained no b64_json image data"))?;
    ensure!(
        data.len() <= MAX_IMAGES,
        "image API returned {} images; image_gen writes at most {MAX_IMAGES}",
        data.len()
    );
    data.iter()
        .map(|item| {
            let encoded = item["b64_json"]
                .as_str()
                .ok_or_else(|| anyhow!("image API response contained no b64_json image data"))?;
            base64::engine::general_purpose::STANDARD
                .decode(encoded)
                .context("image API returned invalid base64 image data")
        })
        .collect()
}

#[cfg(test)]
mod tests;
