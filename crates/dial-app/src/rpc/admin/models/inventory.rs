//! The opt-in inventory, explicit probes, and readiness-aware assignment share a route resolver.
use super::*;
use crate::config::paths::Layout;
use crate::llm::catalog::readiness::{
    Capabilities, Evidence, Readiness, ReadinessState, Role, RoleReadiness, RoleVerifiers,
    VerifyContext,
};
use crate::llm::profiles::ImageGenerationApi;
use anyhow::Result;
use dial_protocol::ErrorCode;
use std::{
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

const RESULT_LIMIT: usize = 512;
const UNPINNED_TTL_SECONDS: u64 = 600;

#[derive(Default)]
pub(super) struct Observations {
    results: BTreeMap<String, Readiness>,
    pending: BTreeSet<String>,
}

impl ModelScan {
    fn observations(&self) -> BTreeMap<String, Readiness> {
        self.1
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .results
            .clone()
    }
}

fn preference(config: &Config, selection: &ModelSelection) -> String {
    let mut endpoint = config.selection_endpoint(selection);
    if let Some(endpoint) = &mut endpoint {
        endpoint.base_url = endpoint.base_url.trim_end_matches('/').to_owned();
    }
    hash(&json!([
        selection.provider,
        selection.model,
        endpoint,
        selection.account_id
    ]))
}

fn hash(value: &Value) -> String {
    dial_core::sha256_hex(value.to_string().as_bytes())
}

struct Candidate {
    entry: catalog::ModelEntry,
    sources: Vec<String>,
    ambiguous: bool,
}

type Candidates = BTreeMap<(String, String, String), Candidate>;

fn candidates(
    config: &Config,
    current: &ModelSelection,
    user_dir: &Path,
    provider: Option<&str>,
    discovered: Option<&[catalog::ModelEntry]>,
    exact: bool,
) -> Candidates {
    let wanted = |id: &str| provider.is_none_or(|p| p == id) && !provider_disabled(config, id);
    let mut rows = Candidates::new();
    let mut add = |entry: catalog::ModelEntry, source: &str, discovered: bool| {
        let s = &entry.selection;
        if !wanted(&s.provider) || s.provider.trim().is_empty() || s.model.trim().is_empty() {
            return;
        }
        // Dedicated routes come exclusively from the service list, never chat discovery,
        // retired assignments, favorites or provider profiles.
        if service(&s.provider) && source != "decision" {
            return;
        }
        let explicit = s.base_url.is_some()
            || s.account_id.is_some()
            || s.api_key_env.is_some()
            || s.headers.is_some()
            || s.protocol.is_some()
            || s.allow_insecure;
        // Bare settings refer to a discovered route, not another endpoint or account.
        if exact
            && !discovered
            && !explicit
            && rows
                .range((s.provider.clone(), s.model.clone(), String::new())..)
                .next()
                .is_some_and(|((p, m, _), _)| p == &s.provider && m == &s.model)
        {
            return;
        }
        let id = (
            s.provider.clone(),
            s.model.clone(),
            if exact {
                preference(config, s)
            } else {
                String::new()
            },
        );
        match rows.entry(id) {
            std::collections::btree_map::Entry::Vacant(slot) => {
                slot.insert(Candidate {
                    entry,
                    sources: vec![source.into()],
                    ambiguous: false,
                });
            }
            std::collections::btree_map::Entry::Occupied(mut slot) => {
                let row = slot.get_mut();
                if source == "installed" && row.entry.metadata.kind != catalog::ModelKind::Unknown {
                    return;
                }
                if !row.sources.iter().any(|prev| prev == source) {
                    row.sources.push(source.into());
                }
                if !exact
                    && (discovered || explicit)
                    && preference(config, s) != preference(config, &row.entry.selection)
                {
                    row.ambiguous = true;
                } else if !discovered && explicit {
                    row.entry.selection.context_window =
                        s.context_window.or(row.entry.selection.context_window);
                } else if source == "installed"
                    && row.entry.metadata.kind == catalog::ModelKind::Unknown
                {
                    row.entry.metadata.kind = catalog::ModelKind::Embedding;
                }
            }
        }
    };
    for entry in picker_entries(config, user_dir, provider, discovered) {
        if discovered.is_some() && entry_source(&entry) == "local" {
            continue; // A fresh FS snapshot below replaces scanned paths, including deletions.
        }
        // A scan is shared across purposes, but must not resurrect an endpoint removed from the
        // saved config while it was running. Account-scoped rows were gated in picker_entries.
        if !is_account_scoped_provider(&entry.selection.provider)
            && !saved_route_allowed(config, &entry.selection)
        {
            continue;
        }
        let source = entry_source(&entry);
        add(entry, source, true);
    }
    if wanted("mlx") {
        if discovered.is_some() {
            for entry in catalog::downloaded_local_models(user_dir) {
                add(entry, "local", true);
            }
        }
        for entry in catalog::incomplete_local_image_candidates() {
            add(entry, "local", true);
        }
    }
    if wanted("ollama") {
        for entry in catalog::installed_ollama_embeddings(config.providers.get("ollama")) {
            add(entry, "installed", true);
        }
    }
    let main = config.selection();
    let configured = std::iter::once((&main, "main".to_owned()))
        .chain(
            config
                .model_roles
                .iter()
                .map(|(role, s)| (s, format!("role:{role}"))),
        )
        .chain(
            config
                .model_favorites
                .iter()
                .map(|s| (s, "favorite".to_owned())),
        )
        .chain(std::iter::once((current, "current".to_owned())));
    let configured_entry = |s: &ModelSelection| catalog::ModelEntry {
        label: s.model.clone(),
        selection: s.clone(),
        source: "Configured".into(),
        available: false,
        metadata: catalog::bundled_model(&s.provider, &s.model)
            .map_or_default(|model| model.metadata()),
    };
    for (selection, source) in configured {
        add(configured_entry(selection), &source, false);
    }
    for (name, profile) in &config.model_profiles {
        add(
            configured_entry(&ModelSelection::new(&profile.provider, &profile.model)),
            &format!("profile:{name}"),
            false,
        );
    }
    let mut providers: BTreeSet<_> = config.providers.keys().map(String::as_str).collect();
    providers.extend([main.provider.as_str(), current.provider.as_str()]);
    providers.extend(provider);
    for id in providers
        .into_iter()
        .filter(|id| wanted(id) && !is_account_scoped_provider(id))
    {
        for model in catalog::bundled_models(id) {
            add(
                configured_entry(&ModelSelection::new(id, &model.id)),
                "catalog",
                false,
            );
        }
    }
    for (provider, model, label, _, _) in decision_services(config) {
        add(
            catalog::ModelEntry {
                label: label.into(),
                selection: service_selection(config, provider, model),
                source: label.into(),
                available: true,
                metadata: Default::default(),
            },
            "decision",
            false,
        );
    }
    // A provider may list a profile-backed generator as a chat model. Resolve the same
    // profile as generation, including its ambiguity rules, without defeating a refusal.
    for row in rows.values_mut() {
        let entry = &mut row.entry;
        if entry.metadata.image_generation != Some(ImageGenerationApi::Disabled)
            && config.model_profiles.values().any(|p| {
                p.provider == entry.selection.provider
                    && p.model == entry.selection.model
                    && p.capabilities.image_generation.is_some()
            })
            && let Some(api) = config
                .with_selection(&entry.selection)
                .active_model_profile()
                .and_then(|profile| profile.capabilities.image_generation)
        {
            entry.metadata.image_generation = Some(api);
        }
    }
    rows
}

fn explicit_role(entry: &catalog::ModelEntry, role: Role) -> bool {
    entry.metadata.declared_operations.supports(role)
}

fn preflight(config: &Config, row: &Candidate, role: Role) -> Option<Readiness> {
    use ReadinessState::{NeedsSetup, Ready, Unverified};
    use catalog::ModelKind::{Chat, Embedding, Image, Unknown};
    let entry = &row.entry;
    let kind = entry.metadata.kind;
    let dedicated = service(&entry.selection.provider);
    let local = entry_source(entry) == "local";
    if role == Role::Image && entry.metadata.image_generation == Some(ImageGenerationApi::Disabled)
    {
        return None;
    }
    let applies = if dedicated {
        role == Role::Decision
    } else if explicit_role(entry, role) {
        true
    } else {
        match role {
            Role::Chat | Role::Decision => {
                matches!(kind, Unknown | Chat)
                    && !entry.metadata.declared_operations.excludes_chat()
            }
            Role::Image => entry.accepts_image_role() || kind == Unknown,
            Role::Embedding => {
                matches!(kind, Unknown | Embedding)
                    && !entry.metadata.declared_operations.excludes_embedding()
            }
        }
    };
    if !applies {
        return None;
    }
    if row.ambiguous {
        return Some(Readiness::new(NeedsSetup, Evidence::Route).reason("ambiguous_route", "More than one endpoint or account matches this model ID. Configure a unique provider route before verifying or assigning it."));
    }
    if role == Role::Embedding
        && (!config.memory.semantic.embedding_base_url.trim().is_empty()
            || !config.memory.semantic.embedding_model.trim().is_empty())
    {
        return Some(Readiness::new(NeedsSetup, Evidence::Route).reason(
            "embedding_override", "Clear the explicit semantic-memory endpoint and model overrides; they take precedence over the embedding role.",
        ));
    }
    // The image adapter checks local components too, plus any explicit [image] override.
    if local
        && role != Role::Image
        && let Some(readiness) = catalog::local_checkpoint_readiness(config, entry).remove(&role)
    {
        return Some(readiness);
    }
    let resolved = config.selection_endpoint(&entry.selection);
    let has_route = local || dedicated || entry.selection.provider == "apple" || resolved.is_some();
    if !has_route {
        return Some(Readiness::new(NeedsSetup, Evidence::Route).reason(
            "route_missing",
            "Configure a provider endpoint for this model.",
        ));
    }
    if let Some(endpoint) = &resolved
        && crate::llm::provider::endpoint_url(&endpoint.base_url, endpoint.allow_insecure).is_err()
    {
        return Some(Readiness::new(NeedsSetup, Evidence::Route).reason(
            "invalid_endpoint",
            "Configure a supported URL for this provider.",
        ));
    }
    if role == Role::Embedding
        && let Some(endpoint) = &resolved
        && !matches!(
            endpoint.protocol,
            Some(
                crate::llm::model_config::ApiProtocol::ChatCompletions
                    | crate::llm::model_config::ApiProtocol::Gemini
                    | crate::llm::model_config::ApiProtocol::Ollama
            )
        )
    {
        return Some(Readiness::new(NeedsSetup, Evidence::Route).reason(
            "embedding_route_unsupported",
            "Configure an embedding-capable OpenAI-compatible, Ollama, or Gemini endpoint.",
        ));
    }
    let adapter = match role {
        Role::Image => Some(crate::tools::net::image_gen::image_role_readiness(
            config, entry,
        )),
        Role::Decision => Some(dial_agent::judgment::decision_role_readiness(config, entry)),
        _ => None,
    };
    if adapter.as_ref().is_some_and(|r| {
        r.state == NeedsSetup || r.reason_code.as_deref() == Some("image_output_route_missing")
    }) {
        return adapter;
    }
    if entry.available && explicit_role(entry, role) && (role != Role::Decision || dedicated) {
        let caps = match role {
            Role::Chat => Capabilities {
                vision: entry.metadata.vision,
                tools: entry.metadata.tools,
                ..Default::default()
            },
            Role::Image => Capabilities {
                text_to_image: Some(true),
                ..Default::default()
            },
            _ => Capabilities::default(),
        };
        return Some(Readiness::new(Ready, Evidence::Declared).with_capabilities(caps));
    }
    adapter.or_else(|| {
        let (code, detail) = if entry.available {
            (
                "operation_unverified",
                "This model is listed, but this operation has not been verified on its route.",
            )
        } else if kind == Image && local {
            (
                "checkpoint_unavailable",
                "Install the required checkpoint components.",
            )
        } else {
            (
                "listing_unverified",
                "This model is configured or cached, but its availability is unknown.",
            )
        };
        Some(Readiness::new(Unverified, Evidence::Metadata).reason(code, detail))
    })
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| time.as_secs())
}

fn stamp(path: &Path) -> Option<(PathBuf, u64, (u64, u32), u64)> {
    let path = std::fs::canonicalize(path).ok()?;
    let metadata = std::fs::metadata(&path).ok()?;
    let modified = metadata.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    #[cfg(unix)]
    let inode = std::os::unix::fs::MetadataExt::ino(&metadata);
    #[cfg(not(unix))]
    let inode = 0;
    Some((
        path,
        metadata.len(),
        (modified.as_secs(), modified.subsec_nanos()),
        inode,
    ))
}

struct Key {
    hash: String,
    persistent: bool,
}

fn observation_key(
    layout: &Layout,
    config: &Config,
    selection: &ModelSelection,
    metadata: &catalog::ModelMetadata,
    role: Role,
) -> Key {
    let mut revision = json!(metadata.ollama_digest);
    let mut local_runtime = Value::Null;
    if selection.provider == "mlx" && selection.base_url.is_none() {
        use crate::llm::local_runtime::LocalEngine;
        let path = Path::new(&selection.model);
        let file = crate::llm::local_format::gguf_file(path);
        // A GGUF is one weight artifact, so identity observes the file, not just its directory.
        // Other layouts without a tracked revision are deliberately not durable.
        if let Some(file) = &file {
            revision = json!(stamp(file));
        }
        local_runtime = json!([
            stamp(path),
            config.local_runtime,
            config
                .local_model_engines
                .get(&LocalEngine::model_key(&selection.model)),
            stamp(&config.python),
            stamp(&config.worker)
        ]);
    }
    let auth = config
        .providers
        .get(&selection.provider)
        .map(|provider| provider.auth);
    let endpoint = config.selection_endpoint(selection);
    let key_value = endpoint
        .as_ref()
        .and_then(|ep| ep.api_key_env.as_ref())
        .and_then(|env| std::env::var(env).ok());
    let headers = endpoint
        .as_ref()
        .and_then(|ep| ep.headers.as_deref())
        .and_then(|headers| crate::llm::model_config::resolve_headers(headers).ok());
    let headers = headers.as_ref().map(|set| set.pairs().collect::<Vec<_>>());
    let account = crate::llm::oauth::active_listing_identity(&layout.user_dir, &selection.provider);
    let profile = config
        .model_profiles
        .values()
        .find(|profile| profile.provider == selection.provider && profile.model == selection.model);
    let settings = match role {
        Role::Chat => json!([config.codex_websocket]),
        Role::Image => json!([
            config.image,
            config.setting_sources.get("image.model"),
            config.setting_sources.get("image.base_url"),
            config.setting_sources.get("image.api")
        ]),
        Role::Embedding => json!(config.memory.semantic),
        Role::Decision => json!([selection.base_url, selection.thinking]),
    };
    let persistent = !revision.is_null();
    let hash = hash(&json!([
        "dial-verified-role-v1",
        env!("CARGO_PKG_VERSION"),
        // The in-memory cache survives a workspace switch on this connection.
        layout.state_dir.as_os_str().as_encoded_bytes(),
        role,
        preference(config, selection),
        account,
        auth,
        key_value,
        headers,
        selection.context_window,
        revision,
        local_runtime,
        profile,
        settings
    ]));
    Key { hash, persistent }
}

fn cache_path(layout: &Layout) -> PathBuf {
    layout.state_dir.join("model-readiness-v1.json")
}

fn cached(layout: &Layout) -> BTreeMap<String, Readiness> {
    let Ok(Some(bytes)) = crate::platform::atomic::read_private(&cache_path(layout)) else {
        return BTreeMap::new();
    };
    if bytes.len() > 256 * 1024 {
        return BTreeMap::new();
    }
    serde_json::from_slice(&bytes).unwrap_or_default()
}

fn cap_results(results: &mut BTreeMap<String, Readiness>) {
    if results.len() > RESULT_LIMIT
        && let Some(id) = results
            .iter()
            .min_by_key(|(_, r)| r.checked_at)
            .map(|(id, _)| id.clone())
    {
        results.remove(&id);
    }
}

fn resolve_readiness(
    config: &Config,
    layout: &Layout,
    row: &Candidate,
    role: Role,
    observations: &BTreeMap<String, Readiness>,
    saved: &BTreeMap<String, Readiness>,
) -> Option<Readiness> {
    let base = preflight(config, row, role)?;
    if base.state == ReadinessState::NeedsSetup || (observations.is_empty() && saved.is_empty()) {
        return Some(base);
    }
    let key = observation_key(
        layout,
        config,
        &row.entry.selection,
        &row.entry.metadata,
        role,
    );
    observations
        .get(&key.hash)
        .filter(|r| {
            key.persistent
                || r.checked_at
                    .is_some_and(|ts| now().saturating_sub(ts) <= UNPINNED_TTL_SECONDS)
        })
        .or_else(|| key.persistent.then(|| saved.get(&key.hash)).flatten())
        .cloned()
        .or(Some(base))
}

/// Only real listings and installed chat models can become defaults. A configured
/// name or a static catalog entry alone is not evidence of availability.
pub(super) fn chat_default(
    layout: &Layout,
    config: &Config,
    scan: Option<&ModelScan>,
) -> Option<Config> {
    let current = config.selection();
    let named = !config.model.trim().is_empty();
    let saved = cached(layout);
    let discovered = scan.and_then(ModelScan::snapshot);
    let observations = scan.map(ModelScan::observations).unwrap_or_default();
    let options: Vec<_> = candidates(
        config,
        &current,
        &layout.user_dir,
        config.provider.as_deref(),
        discovered.as_deref(),
        false,
    )
    .into_values()
    .filter(|row| {
        let s = &row.entry.selection;
        row.entry.available
            && row.entry.supports_chat()
            && (!named || s.model == config.model)
            && (config.endpoint.is_none() || config.selection_endpoint(s) == config.endpoint)
    })
    .collect();
    if named && options.len() != 1 {
        return None;
    }
    // Resolve ambiguity before applying the fallback policy. A favorite or an old
    // API listing is not permission to start using a metered endpoint.
    let mut ranked = Vec::new();
    let mut subscription = None;
    for row in options {
        let s = &row.entry.selection;
        let endpoint = config.selection_endpoint(s);
        let on_device =
            endpoint.is_none() && (entry_source(&row.entry) == "local" || s.provider == "apple");
        if is_account_scoped_provider(&s.provider) {
            // An old general-purpose catalog row isn't proof of active account access.
            let active = subscription.get_or_insert_with(|| {
                catalog::saved_subscription_models(&layout.user_dir)
                    .into_iter()
                    .filter(|entry| entry.available && entry.supports_chat())
                    .map(|entry| preference(config, &entry.selection))
                    .collect::<BTreeSet<_>>()
            });
            if !active.contains(&preference(config, s)) {
                continue;
            }
        } else if !on_device
            && config.endpoint.is_none()
            && (config.provider.is_none()
                || endpoint
                    != config.selection_endpoint(&ModelSelection::new(&s.provider, &s.model)))
        {
            // A provider-specific default must not follow a role or favorite to a
            // different endpoint, even when that route has a recent successful check.
            continue;
        }
        let Some(readiness) =
            resolve_readiness(config, layout, &row, Role::Chat, &observations, &saved)
        else {
            continue;
        };
        // A failed explicit check also reports Unverified. Only a listing that
        // hasn't been checked may fall back to metadata alone.
        let tier = match (readiness.state, readiness.checked_at) {
            (ReadinessState::Ready, Some(_)) => 0,
            (ReadinessState::Ready, None) => 1,
            (ReadinessState::Unverified, None) => 2,
            _ => continue,
        };
        let favorite = row.sources.iter().any(|source| source == "favorite");
        ranked.push(((!on_device, tier, !favorite), row.entry.selection));
    }
    ranked.sort_by_key(|(rank, _)| *rank);
    for (_, selection) in ranked {
        if let Ok(next) = config.with_runtime_selection(&selection)
            && crate::agent::make_backend(&next).is_ok()
        {
            return Some(next);
        }
    }
    None
}

// Selection is not proof of successful inference. Only relax preflight results,
// never an explicit failure or a missing prerequisite.
fn selectable(entry: &catalog::ModelEntry, role: Role, readiness: &Readiness) -> bool {
    match readiness.state {
        ReadinessState::Ready => true,
        ReadinessState::NeedsSetup => false,
        ReadinessState::Unverified if readiness.checked_at.is_some() => false,
        ReadinessState::Unverified => {
            if !entry.available && is_account_scoped_provider(&entry.selection.provider) {
                return false;
            }
            let reason = readiness.reason_code.as_deref();
            match role {
                Role::Image => reason == Some("image_probe_required"),
                Role::Decision => reason == Some("decision_probe_required"),
                Role::Chat | Role::Embedding => {
                    matches!(
                        reason,
                        Some("operation_unverified" | "listing_unverified" | "probe_required")
                    ) && (role == Role::Chat || entry.is_embedding() || explicit_role(entry, role))
                }
            }
        }
    }
}

pub(in crate::rpc) fn inventory_list(
    layout: &Layout,
    config: &Config,
    current: &ModelSelection,
    provider: Option<&str>,
    role: Option<Role>,
    scan: &ModelScan,
    exact: bool,
) -> Vec<Value> {
    let discovered = scan.snapshot();
    let observations = scan.observations();
    let saved = cached(layout);
    candidates(
        config,
        current,
        &layout.user_dir,
        provider,
        discovered.as_deref(),
        exact,
    )
    .into_values()
    .filter_map(|row| {
        let map: RoleReadiness = [Role::Chat, Role::Image, Role::Embedding, Role::Decision]
            .into_iter()
            .filter_map(|r| {
                Some((
                    r,
                    resolve_readiness(config, layout, &row, r, &observations, &saved)?,
                ))
            })
            .collect();
        let eligible: BTreeMap<_, _> = map
            .iter()
            .map(|(&role, readiness)| (role, selectable(&row.entry, role, readiness)))
            .collect();
        let projected = match role {
            Some(role) => Some((role, map.get(&role)?)),
            None => None,
        };
        let selection = &row.entry.selection;
        let matched =
            |s: &ModelSelection| s.provider == selection.provider && s.model == selection.model;
        let is_current = match role {
            Some(Role::Chat) => matched(current),
            Some(Role::Image) => config.role_selection("image").map_or_else(
                || selection.model == config.image.model,
                |s| {
                    matched(s) && (!exact || preference(config, selection) == preference(config, s))
                },
            ),
            Some(Role::Decision) => config.role_selection("decision").is_some_and(matched),
            Some(Role::Embedding) => config.role_selection("embedding").is_some_and(matched),
            None => matched(current),
        };
        let mut value = describe(
            config,
            Row {
                selection: selection.clone(),
                label: row.entry.label.clone(),
                sources: row.sources,
                local: Some(row.entry.metadata),
                listed_window: row.entry.selection.context_window,
                image_output: Some(row.entry.supports_images()),
            },
            is_current,
        );
        value["provider_label"] = json!(if service(&selection.provider) {
            &row.entry.label
        } else {
            row.entry.display_provider()
        });
        if exact {
            value["route_id"] = json!(preference(config, selection));
            value["account_id"] = json!(selection.account_id);
        }
        value["base_url"] = json!(
            selection
                .base_url
                .as_ref()
                .filter(|url| crate::llm::provider::endpoint_url(url, true).is_ok())
        );
        if service(&selection.provider) {
            value["decision_service"] = json!(true);
        }
        if let Some(window) = row.entry.metadata.declared_context_window {
            value["declared_context_window"] = json!(window);
        }
        if let Some(insert) = row.entry.metadata.insert {
            value["insert"] = json!(insert);
        }
        if let Some(image) = eligible.get(&Role::Image) {
            value["image_selectable"] = json!(image);
            value["image_api"] = json!(row.entry.metadata.image_generation);
        }
        if let Some((role, ready)) = projected {
            let enabled = eligible[&role];
            value["enabled"] = json!(enabled);
            if !enabled && let Some(detail) = &ready.detail {
                value["setup_hint"] = json!(detail);
            }
        }
        value["role_selectable"] = json!(eligible);
        value["role_readiness"] = json!(map);
        Some(value)
    })
    .collect()
}

fn lookup(
    layout: &Layout,
    config: &Config,
    current: &ModelSelection,
    scan: &ModelScan,
    role: Role,
    (provider, model, route_id): (&str, &str, Option<&str>),
) -> Result<Candidate> {
    let discovered = scan.snapshot();
    candidates(
        config,
        current,
        &layout.user_dir,
        Some(provider),
        discovered.as_deref(),
        route_id.is_some(),
    )
    .remove(&(
        provider.into(),
        model.into(),
        route_id.unwrap_or_default().into(),
    ))
    .filter(|row| preflight(config, row, role).is_some())
    .ok_or_else(|| {
        crate::rpc::coded(
            ErrorCode::NotFound,
            "Model is not in the inventory for this role; refresh the picker.",
        )
    })
}

pub(in crate::rpc) fn require_ready(
    layout: &Layout,
    config: &Config,
    current: &ModelSelection,
    scan: &ModelScan,
    role: Role,
    provider: &str,
    model: &str,
) -> Result<ModelSelection> {
    select_on_route(
        layout,
        config,
        current,
        scan,
        role,
        (provider, model, None),
        true,
    )
}

pub(super) fn select_on_route(
    layout: &Layout,
    config: &Config,
    current: &ModelSelection,
    scan: &ModelScan,
    role: Role,
    identity: (&str, &str, Option<&str>),
    check_readiness: bool,
) -> Result<ModelSelection> {
    let ticket = scan.0.lock().unwrap_or_else(|p| p.into_inner()).generation;
    let row = lookup(layout, config, current, scan, role, identity)?;
    // A route must be unambiguous even when the caller only wants to save a chat preference.
    if check_readiness || row.ambiguous {
        let observations = scan
            .1
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .results
            .clone();
        let ready = resolve_readiness(config, layout, &row, role, &observations, &cached(layout))
            .expect("lookup checks applicability");
        if !selectable(&row.entry, role, &ready) {
            return Err(crate::rpc::coded(
                ErrorCode::Refused,
                ready
                    .detail
                    .as_deref()
                    .unwrap_or("This model is not available for the requested role."),
            ));
        }
    }
    if scan.0.lock().unwrap_or_else(|p| p.into_inner()).generation != ticket {
        return Err(crate::rpc::coded(
            ErrorCode::Busy,
            "The model catalog changed. Refresh the picker and try again.",
        ));
    }
    let mut selection = row.entry.selection;
    if let Some(endpoint) = config.selection_endpoint(&selection) {
        // Bind to the resolved endpoint even if the session's effective provider defaults
        // have not been rebuilt yet.
        selection.base_url = Some(endpoint.base_url);
        selection.protocol = endpoint.protocol;
        selection.headers = endpoint.headers;
        selection.api_key_env = endpoint.api_key_env;
        selection.allow_insecure = endpoint.allow_insecure;
        selection.account_id = endpoint.account_id;
    }
    Ok(selection)
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct VerifyChoice {
    role: Role,
    provider: String,
    model_id: String,
    route_id: Option<String>,
}

fn registry() -> RoleVerifiers {
    let mut verifiers = RoleVerifiers::default();
    verifiers.register(Role::Chat, super::chat_verifier::verify_chat_role);
    verifiers.register(Role::Image, crate::tools::net::image_gen::verify_image_role);
    verifiers.register(Role::Decision, dial_agent::judgment::verify_decision_role);
    dial_storage::storage::memory_backend::register_embedding_verifier(&mut verifiers);
    verifiers
}

struct Pending<'a> {
    scan: &'a ModelScan,
    hash: &'a str,
}

impl Drop for Pending<'_> {
    fn drop(&mut self) {
        self.scan
            .1
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .pending
            .remove(self.hash);
    }
}

pub(in crate::rpc) fn verify_role(
    layout: &Layout,
    config: &Config,
    current: &ModelSelection,
    scan: &ModelScan,
    params: &Value,
    cancel: Arc<AtomicBool>,
    fresh: impl FnOnce() -> Result<(Layout, Config)>,
) -> Result<Value> {
    verify_with(
        (layout, config),
        current,
        scan,
        params,
        cancel,
        fresh,
        &registry(),
    )
}

fn verify_with(
    (layout, config): (&Layout, &Config),
    current: &ModelSelection,
    scan: &ModelScan,
    params: &Value,
    cancel: Arc<AtomicBool>,
    fresh: impl FnOnce() -> Result<(Layout, Config)>,
    verifiers: &RoleVerifiers,
) -> Result<Value> {
    use crate::rpc::coded;
    let choice: VerifyChoice = crate::rpc::decode_params(params)?;
    if choice.provider.trim().is_empty() || choice.model_id.trim().is_empty() {
        return Err(coded(
            ErrorCode::InvalidParams,
            "provider and model_id must not be empty",
        ));
    }
    layout.ensure_project_outside_storage()?;
    let role = choice.role;
    let ticket = scan.0.lock().unwrap_or_else(|p| p.into_inner()).generation;
    let row = lookup(
        layout,
        config,
        current,
        scan,
        role,
        (
            &choice.provider,
            &choice.model_id,
            choice.route_id.as_deref(),
        ),
    )?;
    let base = preflight(config, &row, role).expect("lookup checks applicability");
    if base.state == ReadinessState::NeedsSetup {
        return Ok(json!({"role":role,"readiness":base}));
    }
    let key = observation_key(
        layout,
        config,
        &row.entry.selection,
        &row.entry.metadata,
        role,
    );
    {
        let mut obs = scan.1.lock().unwrap_or_else(|p| p.into_inner());
        if !obs.pending.insert(key.hash.clone()) {
            return Err(coded(
                ErrorCode::Busy,
                "This model route is already being verified for this role.",
            ));
        }
    }
    let _pending = Pending {
        scan,
        hash: &key.hash,
    };
    if cancel.load(Ordering::SeqCst) {
        return Err(coded(ErrorCode::Busy, "Verification cancelled."));
    }
    let mut result = verifiers.get(role).map_or_else(
        || {
            Readiness::new(ReadinessState::Unverified, Evidence::Route).reason(
                "verifier_unavailable",
                "This engine has no explicit verification adapter for the role.",
            )
        },
        |probe| {
            probe(&VerifyContext {
                role,
                entry: &row.entry,
                config,
                layout,
                cancel: cancel.clone(),
            })
        },
    );
    result.checked_at = Some(now());
    if cancel.load(Ordering::SeqCst) {
        return Err(coded(ErrorCode::Busy, "Verification cancelled."));
    }
    let stale = || {
        coded(
            ErrorCode::Busy,
            "The model route or settings changed during verification. Refresh the picker and try again.",
        )
    };
    let (new_layout, new_config) = fresh()?;
    if new_layout.state_dir != layout.state_dir {
        return Err(stale());
    }
    let new_row = lookup(
        &new_layout,
        &new_config,
        current,
        scan,
        role,
        (
            &choice.provider,
            &choice.model_id,
            choice.route_id.as_deref(),
        ),
    )
    .map_err(|_| stale())?;
    if preflight(&new_config, &new_row, role).is_none_or(|r| r.state == ReadinessState::NeedsSetup)
        || observation_key(
            &new_layout,
            &new_config,
            &new_row.entry.selection,
            &new_row.entry.metadata,
            role,
        )
        .hash
            != key.hash
    {
        return Err(stale());
    }
    // Publish against the same generation that the lookup used. Do not hold controller config
    // locks across the probe, nor hold the scan lock across durable file I/O.
    {
        let state = scan.0.lock().unwrap_or_else(|p| p.into_inner());
        if cancel.load(Ordering::SeqCst) {
            return Err(coded(ErrorCode::Busy, "Verification cancelled."));
        }
        if state.generation != ticket {
            return Err(stale());
        }
        let mut obs = scan.1.lock().unwrap_or_else(|p| p.into_inner());
        obs.results.insert(key.hash.clone(), result.clone());
        cap_results(&mut obs.results);
    }
    if key.persistent {
        let path = cache_path(layout);
        if let Ok(_lock) = crate::config::settings_store::try_locked(&path) {
            let mut saved = cached(layout);
            // Persist structured evidence only; never put adapter/provider diagnostics on disk.
            saved.insert(
                key.hash.clone(),
                Readiness {
                    reason_code: (result.state != ReadinessState::Ready).then(|| "probe_not_ready".into()),
                    detail: (result.state != ReadinessState::Ready).then(|| "The last explicit check did not verify this route. Verify again to retry and see current details.".into()),
                    ..result.clone()
                },
            );
            cap_results(&mut saved);
            let _ = crate::platform::atomic::write_private(&path, &serde_json::to_vec(&saved)?);
        }
    }
    Ok(json!({"role":role,"readiness":result}))
}

#[cfg(test)]
mod tests;
