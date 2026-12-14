//! Applying overlay events as semantic configuration changes.

use crate::app::overlay::auth::{PreparedModel, PreparedVoice};
use crate::app::overlay::compute::compute_starts;
use crate::app::overlay::env::{OverlayEnv, favorite_routes, settings_tables};
use crate::app::overlay::{ActiveOverlay, start_streaming_job};
use crate::app::selection::{
    assignment_thinking_changes, clear_role_changes, main_thinking_changes, provider_changes,
    role_thinking_changes,
};
use crate::app::shell::Shell;
use crate::config::selection::changes as selection_changes;
use crate::config::settings_store::{self, Change};
use crate::config::types::{Approval, Config};
use crate::llm::catalog;
use crate::ui::overlay::{OverlayEvent, PresetAction};
use anyhow::{Result, ensure};
use std::cell::RefCell;
use std::sync::atomic::Ordering;

const WAITING_FOR_LOGIN: &str =
    "No browser? Close this panel for the sign-in URL. Sign-in stays active.";

impl OverlayEnv<'_> {
    /// Returns true when the overlay should close.
    pub(super) fn apply(&mut self, event: OverlayEvent, overlay: &mut ActiveOverlay) -> bool {
        let overlay = overlay.content_mut();
        match event {
            OverlayEvent::Close => {
                if self
                    .auth_job
                    .as_ref()
                    .is_some_and(|job| job.model.is_some())
                {
                    self.auth_job.take();
                }
                return true;
            }
            OverlayEvent::None => {}
            OverlayEvent::SetupDep { id } => self.start_setup(overlay, id),
            OverlayEvent::JobStop { name } => {
                let outcome = self
                    .background_control
                    .ok_or_else(|| anyhow::anyhow!("background job control is unavailable"))
                    .and_then(|background| background.kill_job(&name).map_err(anyhow::Error::msg));
                self.report(overlay, outcome);
            }
            OverlayEvent::JobDismiss { name } => {
                let outcome = self
                    .background_control
                    .ok_or_else(|| anyhow::anyhow!("background job control is unavailable"))
                    .and_then(|background| {
                        background.dismiss_job(&name).map_err(anyhow::Error::msg)
                    });
                self.report(overlay, outcome);
            }
            OverlayEvent::JobInput { name, bytes } => {
                let outcome = if matches!(self.pty_approval, Approval::Readonly) {
                    Err(anyhow::anyhow!(
                        "PTY input is unavailable in read-only approval mode"
                    ))
                } else if bytes.len() > 64 * 1024 {
                    Err(anyhow::anyhow!("interactive PTY input exceeds 64 KiB"))
                } else if let Some(background) = &self.background_control {
                    background
                        .attach_user_pty(&name, &bytes)
                        .map(|written| format!("sent {written} bytes to {name}"))
                        .map_err(anyhow::Error::msg)
                } else {
                    Err(anyhow::anyhow!("background job control is unavailable"))
                };
                self.report(overlay, outcome);
            }
            OverlayEvent::Set { path, value, scope } => {
                *self.scope = scope;
                if path == "model_favorites" {
                    let outcome = (|| -> Result<Config> {
                        let config = self.latest.as_ref().unwrap_or(&self.app.config);
                        let mut favorites: Vec<crate::llm::model_config::ModelSelection> =
                            value.try_into()?;
                        for favorite in &mut favorites {
                            config.prepare_picker_save(favorite, "main", scope)?;
                        }
                        let value = toml::Value::try_from(favorites)?;
                        self.save(&[Change::Set { path, value }], scope)
                    })();
                    self.report(overlay, outcome.map(|_| "Favorites saved".to_owned()));
                    if let (ActiveOverlay::Models(models), Some(config)) = (overlay, &self.latest) {
                        models.set_favorites(favorite_routes(config));
                    }
                } else {
                    let mut changes = vec![Change::Set {
                        path: path.clone(),
                        value,
                    }];
                    // The embedding override saves as a pair: add the half the panel held back.
                    let partner = crate::config::schema::pair_partner(&path);
                    if let ActiveOverlay::Settings(settings) = &mut *overlay
                        && let Some((staged, staged_value)) = settings.take_staged_pair()
                        && Some(staged.as_str()) == partner
                    {
                        changes.push(Change::Set {
                            path: staged,
                            value: staged_value,
                        });
                    }
                    self.setting(overlay, &path, &changes, scope);
                }
            }
            OverlayEvent::Unset { path, scope } => {
                *self.scope = scope;
                let mut changes = vec![Change::Remove { path: path.clone() }];
                // Clearing one half of the embedding override clears the pair.
                if let Some(partner) = crate::config::schema::pair_partner(&path) {
                    changes.push(Change::Remove {
                        path: partner.to_owned(),
                    });
                }
                self.setting(overlay, &path, &changes, scope);
            }
            OverlayEvent::UnsetMany { paths, scope } => {
                self.unset_many(overlay, &paths, scope);
            }
            OverlayEvent::AssignModel {
                role,
                mut selection,
                scope,
            } => {
                *self.scope = scope;
                let config = self
                    .latest
                    .clone()
                    .unwrap_or_else(|| self.app.config.clone());
                let embedding_role = role == "embedding";
                let main_role = role == "main";
                let mut saved = false;
                let outcome = (|| -> Result<String> {
                    // Selecting a model applies it directly; there is no confirmation screen.
                    config.prepare_picker_save(&mut selection, &role, scope)?;
                    let mut changes = selection_changes(&config, &selection, &role)?;
                    changes.extend(assignment_thinking_changes(&config, &role, &selection)?);
                    let review = settings_store::review_model_config(
                        &self.app.layout,
                        scope,
                        &changes,
                        Some(&role),
                    )?;
                    let changes = review.changes().to_vec();
                    let level = selection
                        .thinking
                        .as_deref()
                        .map(|level| format!(" · thinking {level}"))
                        .unwrap_or_default();
                    let message = if role == "main" {
                        format!("switched to {}{level}", selection.display_name())
                    } else {
                        format!("{role} set to {}{level}", selection.display_name())
                    };
                    // OS models and Laya's typed service do not use chat-weight acquisition.
                    if crate::config::selection::requires_local_preparation(&config, &selection) {
                        let model = selection.model.clone();
                        let layout = self.app.layout.clone();
                        let config_python = config.python.clone();
                        let started =
                            start_streaming_job(self.auth_job, "Model", move |cancel, progress| {
                                let mut python = crate::llm::download::hub_python(
                                    &layout.user_dir,
                                    &config_python,
                                );
                                if !python.is_file() {
                                    progress("Installing Hugging Face download helper…");
                                    crate::setup::deps::run::install_and_save(
                                        &layout,
                                        crate::llm::download::HUB_HELPER,
                                        &cancel,
                                        progress,
                                    )?;
                                    python = crate::llm::download::hub_python(
                                        &layout.user_dir,
                                        &config_python,
                                    );
                                }
                                let progress = RefCell::new(progress);
                                crate::llm::download::ensure_local_model_with(
                                    &python,
                                    &model,
                                    &crate::llm::download::Choice::Auto,
                                    &cancel,
                                    &|line| progress.borrow_mut()(line),
                                )?;
                                ensure!(
                                    !cancel.load(Ordering::SeqCst),
                                    "model selection cancelled"
                                );
                                Ok(message)
                            });
                        ensure!(
                            started,
                            "Another background operation is still running; try again when it finishes."
                        );
                        self.auth_job.as_mut().unwrap().model = Some(PreparedModel {
                            changes,
                            role: Some(role),
                            scope,
                            voice: None,
                            review: Some(review),
                        });
                        Ok("Preparing model in the background; settings save only on success. Esc closes this panel and cancels preparation.".into())
                    } else {
                        ensure!(
                            !self
                                .auth_job
                                .as_ref()
                                .is_some_and(|job| job.model.is_some()),
                            "Cancel the pending model selection first (Esc)."
                        );
                        self.app.save_reviewed_model_settings(&review)?;
                        self.reload_saved()?;
                        saved = true;
                        Ok(message)
                    }
                })();
                let assigned = outcome.is_ok() && saved;
                let outcome = match outcome {
                    Ok(message) if assigned && embedding_role => {
                        Ok(match self.queue_semantic_offer() {
                            Some(note) => format!("{message}. {note}"),
                            None => message,
                        })
                    }
                    other => other,
                };
                self.report(overlay, outcome);
                self.refresh_roles(overlay);
                // The Settings Embedding model row shows the role and may complete a pending switch.
                if assigned
                    && let (ActiveOverlay::Settings(settings), Some(fresh)) =
                        (&mut *overlay, &self.latest)
                    && let Ok((values, global, project)) = settings_tables(self.app, fresh)
                {
                    settings.replace_values(values, project, global);
                    settings.roles_changed();
                }
                // First-run setup is done once a main model is chosen; the landing page follows.
                if assigned && self.first_run && main_role && self.next.is_none() {
                    return true;
                }
                if assigned
                    && self.next.is_none()
                    && matches!(self.history.last(), Some(ActiveOverlay::Settings(_)))
                {
                    self.next = Some("navigate:back".into());
                    return true;
                }
            }
            OverlayEvent::DownloadSetting { path, value, scope } => {
                *self.scope = scope;
                let config = self
                    .latest
                    .clone()
                    .unwrap_or_else(|| self.app.config.clone());
                let outcome = (|| -> Result<String> {
                    let changes = vec![Change::Set {
                        path: path.clone(),
                        value: toml::Value::String(value.clone()),
                    }];
                    // Refuse an invalid value before spending a download on it.
                    settings_store::preview_config(
                        &self.app.layout,
                        scope,
                        &changes,
                        &self.app.overlay,
                    )?;
                    let message = format!("{path} set to {value}");
                    let model = value.clone();
                    let layout = self.app.layout.clone();
                    let config_python = config.python.clone();
                    let started =
                        start_streaming_job(self.auth_job, "Model", move |cancel, progress| {
                            let mut python =
                                crate::llm::download::hub_python(&layout.user_dir, &config_python);
                            if !python.is_file() {
                                progress("Installing Hugging Face download helper…");
                                crate::setup::deps::run::install_and_save(
                                    &layout,
                                    crate::llm::download::HUB_HELPER,
                                    &cancel,
                                    progress,
                                )?;
                                python = crate::llm::download::hub_python(
                                    &layout.user_dir,
                                    &config_python,
                                );
                            }
                            let progress = RefCell::new(progress);
                            crate::llm::download::ensure_local_model_with(
                                &python,
                                &model,
                                &crate::llm::download::Choice::Auto,
                                &cancel,
                                &|line| progress.borrow_mut()(line),
                            )?;
                            ensure!(!cancel.load(Ordering::SeqCst), "download cancelled");
                            Ok(message)
                        });
                    ensure!(
                        started,
                        "Another background operation is still running; try again when it finishes."
                    );
                    self.auth_job.as_mut().unwrap().model = Some(PreparedModel {
                        changes,
                        role: None,
                        scope,
                        voice: None,
                        review: None,
                    });
                    Ok(format!(
                        "Downloading {value} in the background; {path} saves only on success. Esc closes this panel and cancels the download."
                    ))
                })();
                self.report(overlay, outcome);
            }
            OverlayEvent::InstallVoice { path, value, scope } => {
                *self.scope = scope;
                let config = self
                    .latest
                    .clone()
                    .unwrap_or_else(|| self.app.config.clone());
                let layout = self.app.layout.clone();
                let outcome = (|| -> Result<String> {
                    ensure!(
                        crate::setup::voice::recipe_for(&path, &value).is_some(),
                        "unsupported voice setup choice"
                    );
                    let changes = vec![Change::Set {
                        path: path.clone(),
                        value: toml::Value::String(value.clone()),
                    }];
                    settings_store::preview_config(&layout, scope, &changes, &self.app.overlay)?;
                    let message = format!("{path} set to {value}; voice backend is ready");
                    let setup_path = path.clone();
                    let setup_value = value.clone();
                    let (prepared_tx, prepared_rx) = std::sync::mpsc::channel();
                    let original_voice = config.voice.clone();
                    let started =
                        start_streaming_job(self.auth_job, "Voice", move |cancel, progress| {
                            let prepared = crate::setup::voice::prepare(
                                &layout,
                                &config,
                                &setup_path,
                                &setup_value,
                                &cancel,
                                progress,
                            )?;
                            ensure!(!cancel.load(Ordering::SeqCst), "voice setup cancelled");
                            prepared_tx
                                .send(prepared)
                                .map_err(|_| anyhow::anyhow!("voice setup cancelled"))?;
                            Ok(message)
                        });
                    ensure!(
                        started,
                        "Another background operation is still running; try again when it finishes."
                    );
                    self.auth_job.as_mut().unwrap().model = Some(PreparedModel {
                        changes,
                        role: None,
                        scope,
                        review: None,
                        voice: Some(PreparedVoice {
                            original: original_voice,
                            changes: prepared_rx,
                        }),
                    });
                    if let ActiveOverlay::Settings(settings) = &mut *overlay {
                        settings.set_setup_pending(true);
                    }
                    Ok(format!(
                        "Setting up {value} in the background; {path} saves only on success. Esc closes this panel and cancels setup."
                    ))
                })();
                self.report(overlay, outcome);
            }
            OverlayEvent::ClearRole { role, scope } => {
                *self.scope = scope;
                let outcome = (|| -> Result<String> {
                    // Clearing a role applies directly; there is no confirmation screen.
                    // Clearing a role retains its existing scope semantics, unlike explicit assignment.
                    let changes = clear_role_changes(&role, scope)?;
                    let review = settings_store::review_model_config(
                        &self.app.layout,
                        scope,
                        &changes,
                        None,
                    )?;
                    self.app.save_reviewed_model_settings(&review)?;
                    let config = self.reload_saved()?;
                    Ok(if config.role_selection(&role).is_some() {
                        format!(
                            "{role}: {scope:?} assignment removed, but another scope still assigns a model; Ctrl+B switches scope"
                        )
                    } else {
                        format!("{role} assignment cleared")
                    })
                })();
                self.report(overlay, outcome);
                self.refresh_roles(overlay);
            }
            OverlayEvent::SetThinking { role, level, scope } => {
                *self.scope = scope;
                let config = self
                    .latest
                    .clone()
                    .unwrap_or_else(|| self.app.config.clone());
                let outcome = (|| -> Result<String> {
                    let changes = if role == "main" {
                        main_thinking_changes(&config, &level)?
                    } else {
                        role_thinking_changes(&config, &role, &level)?
                    };
                    self.save(&changes, scope)?;
                    Ok(format!("{role} thinking set to {level}"))
                })();
                self.report(overlay, outcome);
                self.refresh_roles(overlay);
            }
            OverlayEvent::Preset(action) => {
                let config = self
                    .latest
                    .clone()
                    .unwrap_or_else(|| self.app.config.clone());
                let layout = self.app.layout.clone();
                let outcome = (|| -> Result<String> {
                    use crate::app::presets::{self, Save};
                    let (changes, message) = match &action {
                        PresetAction::Apply(name) => (
                            presets::apply_named(&config, name)?,
                            format!("Applied preset {name}"),
                        ),
                        PresetAction::Create(name) => (
                            presets::save_changes(&config, name, Save::Create)?,
                            format!("Saved the current roles as preset {name}"),
                        ),
                        PresetAction::Update(name) => (
                            presets::save_changes(&config, name, Save::Update)?,
                            format!("Preset {name} now holds the current roles"),
                        ),
                        PresetAction::Rename { from, to } => (
                            presets::rename_changes(&layout, &config, from, to)?,
                            format!("Renamed preset {from} to {to}"),
                        ),
                        PresetAction::Delete(name) => (
                            presets::delete_changes(&layout, &config, name)?,
                            format!("Deleted preset {name}"),
                        ),
                    };
                    self.save(&changes, settings_store::Scope::Global)?;
                    Ok(message)
                })();
                self.report(overlay, outcome);
                self.refresh_roles(overlay);
            }
            OverlayEvent::AddProvider { id, spec, scope } => {
                *self.scope = scope;
                let changes = if matches!(id.as_str(), "mlx" | "apple") && spec.enabled {
                    vec![Change::Remove {
                        path: format!("providers.{id}"),
                    }]
                } else {
                    provider_changes(&id, &spec)
                };
                let outcome = self.save(&changes, scope);
                if let (Ok(config), ActiveOverlay::Providers(providers)) = (&outcome, &mut *overlay)
                {
                    providers.set_configured(config.providers.clone());
                }
                if let Ok(config) = &outcome {
                    self.catalog.refresh_config(self.app, config);
                }
                self.report(overlay, outcome.map(|_| format!("provider {id} updated")));
            }
            OverlayEvent::RemoveProvider { id, scope } => {
                *self.scope = scope;
                let outcome = (|| -> Result<String> {
                    let config = self.app.reload()?;
                    let mut urls = Vec::new();
                    for layer in [
                        settings_store::Scope::Global,
                        settings_store::Scope::Project,
                    ] {
                        let table = settings_store::load_layer(&self.app.layout, layer)?;
                        if let Some(base) =
                            crate::config::schema::get(&table, &format!("providers.{id}.base_url"))
                                .and_then(toml::Value::as_str)
                        {
                            urls.push(base.to_owned());
                        }
                    }
                    if let Some(spec) = config.providers.get(&id) {
                        urls.push(spec.base_url.clone());
                    }
                    if let Some(found) = self.catalog.get() {
                        urls.extend(
                            found
                                .providers
                                .iter()
                                .filter(|p| p.id == id)
                                .filter_map(|p| p.base_url.clone()),
                        );
                    }
                    // Cancel a pending login before it can save credentials again.
                    let auth_name = crate::llm::oauth::flow(&id)
                        .map(|flow| flow.name)
                        .unwrap_or(match id.as_str() {
                            "anthropic" => "Claude",
                            "chatgpt" => "ChatGPT",
                            "openrouter" => "OpenRouter",
                            _ => "",
                        });
                    if self
                        .auth_job
                        .as_ref()
                        .is_some_and(|job| job.label == auth_name)
                    {
                        self.auth_job.take();
                    }
                    self.app.reset_provider(scope, &id)?;
                    let fresh = self.reload_saved()?;
                    if let ActiveOverlay::Providers(providers) = &mut *overlay {
                        providers.set_configured(fresh.providers.clone());
                    }
                    self.catalog.refresh_config(self.app, &fresh);
                    catalog::remove_provider_credentials(&self.app.layout.user_dir, &id, &urls)
                        .map_err(|error| anyhow::anyhow!("Provider reset saved, but saved-key/sign-in cleanup failed: {error:#}"))?;
                    Ok(format!(
                        "{id} reset to not set up; saved keys and sign-ins removed. Environment variables, external servers and model files are unchanged."
                    ))
                })();
                self.report(overlay, outcome);
            }
            OverlayEvent::SaveCredential {
                provider,
                base_url,
                mut token,
            } => {
                let verified = matches!(provider.as_str(), "openai" | "anthropic");
                let outcome = catalog::verify_and_save_credential(
                    &self.app.layout.user_dir,
                    &provider,
                    &base_url,
                    &mut token,
                );
                let success = if verified {
                    format!("{provider} API key verified and saved (owner-only file)")
                } else {
                    "API key saved (owner-only file)".to_owned()
                };
                self.report(overlay, outcome.map(|_| success));
                self.catalog.refresh(self.app);
            }
            OverlayEvent::OpenRouterLogin => {
                let dir = self.app.layout.user_dir.clone();
                // A streaming job: the sign-in URL is progress, so it reaches the transcript even
                // when no browser opens and the user completes the callback by hand.
                let started =
                    start_streaming_job(self.auth_job, "OpenRouter", move |cancel, progress| {
                        let mut key = crate::llm::auth::openrouter_login(cancel, progress)?;
                        catalog::verify_and_save_credential(
                            &dir,
                            "openrouter",
                            catalog::OPENROUTER_BASE_URL,
                            key.as_mut_string(),
                        )?;
                        Ok("OpenRouter sign-in verified; key saved locally".into())
                    });
                if started {
                    self.report(
                        overlay,
                        Ok("Waiting for OpenRouter sign-in in your browser; sign-in continues if you close this panel".into()),
                    );
                } else {
                    self.report(
                        overlay,
                        Err(anyhow::anyhow!(
                            "An authentication action is already running"
                        )),
                    );
                }
            }
            OverlayEvent::ChatGptLogin { client_id } => {
                let dir = self.app.layout.user_dir.clone();
                self.start_auth(overlay, "ChatGPT", WAITING_FOR_LOGIN, move |cancel| {
                    let ui = crate::llm::oauth::BannerInteraction { id: "openai" };
                    let login = crate::llm::oauth::Login { ui: &ui, cancel };
                    crate::llm::chatgpt::login(&dir, client_id.as_deref(), &login)
                });
            }
            OverlayEvent::ChatGptCancel => {
                self.auth_job.take();
                if let ActiveOverlay::Providers(providers) = overlay {
                    providers.set_chatgpt_pending(false);
                }
                self.report(overlay, Ok("Cancelled pending ChatGPT sign-in".into()));
            }
            OverlayEvent::ChatGptSelect { client_id } => {
                let dir = self.app.layout.user_dir.clone();
                self.start_auth(overlay, "ChatGPT", "Selecting account…", move |_| {
                    crate::llm::chatgpt::select_account(&dir, &client_id).map(|_| {
                        "ChatGPT account selected; choose an available model in /models".into()
                    })
                });
            }
            OverlayEvent::ChatGptSignOut { client_id } => {
                let dir = self.app.layout.user_dir.clone();
                self.start_auth(overlay, "ChatGPT", "Signing out…", move |cancel| {
                    crate::llm::chatgpt::sign_out(&dir, &client_id, cancel)
                });
            }
            OverlayEvent::AnthropicLogin => {
                let dir = self.app.layout.user_dir.clone();
                self.start_auth(overlay, "Claude", WAITING_FOR_LOGIN, move |cancel| {
                    let ui = crate::llm::oauth::BannerInteraction { id: "anthropic" };
                    let login = crate::llm::oauth::Login { ui: &ui, cancel };
                    crate::llm::anthropic_oauth::login(&dir, &login)
                });
            }
            OverlayEvent::AnthropicSignOut => {
                // A login still waiting for its callback would re-save tokens after sign-out.
                if self
                    .auth_job
                    .as_ref()
                    .is_some_and(|job| job.label == "Claude")
                {
                    self.auth_job.take();
                }
                let outcome = crate::llm::anthropic_oauth::sign_out(&self.app.layout.user_dir);
                if outcome.is_ok()
                    && let ActiveOverlay::Providers(providers) = &mut *overlay
                {
                    providers.set_anthropic_signed_in(false);
                }
                self.report(overlay, outcome);
                self.catalog.refresh(self.app);
            }
            OverlayEvent::OAuthLogin { id } => match crate::llm::oauth::flow(&id) {
                Some(flow) if flow.needs_terminal => {
                    self.next = Some(format!("oauth_terminal:{}", flow.id));
                    return true;
                }
                Some(flow) => {
                    let dir = self.app.layout.user_dir.clone();
                    self.start_auth(overlay, flow.name, WAITING_FOR_LOGIN, move |cancel| {
                        let ui = crate::llm::oauth::BannerInteraction { id: flow.id };
                        crate::llm::oauth::login(&dir, flow.id, &ui, cancel)
                    });
                }
                None => self.report(
                    overlay,
                    Err(anyhow::anyhow!("Unknown sign-in provider '{id}'")),
                ),
            },
            OverlayEvent::OAuthSignOut { id } => match crate::llm::oauth::flow(&id) {
                Some(flow) => {
                    if self
                        .auth_job
                        .as_ref()
                        .is_some_and(|job| job.label == flow.name)
                    {
                        self.auth_job.take();
                    }
                    let outcome = crate::llm::oauth::sign_out(&self.app.layout.user_dir, flow.id);
                    if outcome.is_ok()
                        && let ActiveOverlay::Providers(providers) = &mut *overlay
                    {
                        providers.set_oauth_accounts(crate::llm::oauth::accounts_by_provider(
                            &self.app.layout.user_dir,
                        ));
                    }
                    self.report(overlay, outcome);
                    self.catalog.refresh(self.app);
                }
                None => self.report(
                    overlay,
                    Err(anyhow::anyhow!("Unknown sign-in provider '{id}'")),
                ),
            },
            OverlayEvent::OAuthSelectAccount { id, key } => match crate::llm::oauth::flow(&id) {
                Some(flow) => {
                    let outcome =
                        crate::llm::oauth::select_account(&self.app.layout.user_dir, flow.id, &key);
                    if outcome.is_ok()
                        && let ActiveOverlay::Providers(providers) = &mut *overlay
                    {
                        providers.set_oauth_accounts(crate::llm::oauth::accounts_by_provider(
                            &self.app.layout.user_dir,
                        ));
                    }
                    self.report(overlay, outcome);
                    self.catalog.refresh(self.app);
                }
                None => self.report(
                    overlay,
                    Err(anyhow::anyhow!("Unknown sign-in provider '{id}'")),
                ),
            },
            OverlayEvent::OAuthRemoveAccount { id, key } => match crate::llm::oauth::flow(&id) {
                Some(flow) => {
                    let outcome = crate::llm::oauth::sign_out_account(
                        &self.app.layout.user_dir,
                        flow.id,
                        &key,
                    );
                    if outcome.is_ok()
                        && let ActiveOverlay::Providers(providers) = &mut *overlay
                    {
                        providers.set_oauth_accounts(crate::llm::oauth::accounts_by_provider(
                            &self.app.layout.user_dir,
                        ));
                    }
                    self.report(overlay, outcome);
                    self.catalog.refresh(self.app);
                }
                None => self.report(
                    overlay,
                    Err(anyhow::anyhow!("Unknown sign-in provider '{id}'")),
                ),
            },
            OverlayEvent::RemoveCredential { base_url } => {
                let dir = self.app.layout.user_dir.clone();
                let outcome = catalog::remove_credential(&dir, &base_url)
                    .map(|_| "API key removed; sign-ins are unchanged".to_owned());
                self.report(overlay, outcome);
                self.catalog.refresh(self.app);
            }
            OverlayEvent::Refresh => self.catalog.refresh(self.app),
            OverlayEvent::VerifyLora(selection) => {
                self.verify_lora = Some(selection);
                return true;
            }
            OverlayEvent::PreviewTheme(Some(name)) => {
                let _ = self.themes.preview(&name);
            }
            OverlayEvent::PreviewTheme(None) => self.themes.restore(),
            OverlayEvent::Rebind { action, chords } => {
                let chords: Vec<&str> = chords.iter().map(String::as_str).collect();
                let outcome = self
                    .keys
                    .edit_and_save(&self.app.layout.user_dir, action, &chords);
                if let ActiveOverlay::Shortcuts(shortcuts) = overlay {
                    shortcuts.settled(
                        outcome
                            .map(|_| "Saved for all projects; shortcuts are active now".to_owned())
                            .map_err(|error| format!("{error:#}")),
                    );
                }
            }
            OverlayEvent::Action(action) => {
                if action == "backup-models:save" {
                    if let ActiveOverlay::BackupModels(panel) = overlay {
                        let outcome = (|| -> Result<Config> {
                            let layer =
                                settings_store::load_layer(&self.app.layout, panel.scope())?;
                            let changes = panel.changes(&layer)?;
                            self.app
                                .save_settings_checked(panel.scope(), &changes, |_| {
                                    ensure!(
                                        settings_store::load_layer(
                                            &self.app.layout,
                                            panel.scope()
                                        )? == layer,
                                        "Backup settings changed; review again"
                                    );
                                    panel.check_unchanged(&self.app.reload()?)
                                })?;
                            self.reload_saved()
                        })();
                        match outcome {
                            Ok(config) => {
                                if let Ok(project) = settings_store::load_layer(
                                    &self.app.layout,
                                    settings_store::Scope::Project,
                                ) {
                                    panel.set_project_layer(project);
                                }
                                panel.saved(config);
                            }
                            Err(error) => panel.banner(format!("{error:#}"), true),
                        }
                    }
                    return false;
                }
                if let Some(payload) = action.strip_prefix("extensions:") {
                    Shell::queue_extensions(self.extensions_pending, *self.scope, payload, overlay);
                } else if let Some(payload) = action.strip_prefix("compute:") {
                    if let Some(monitor) = &self.compute_monitor {
                        match serde_json::from_str(payload)
                            .map_err(anyhow::Error::from)
                            .and_then(|action| {
                                monitor
                                    .commands
                                    .try_send(action)
                                    .map_err(anyhow::Error::from)
                            }) {
                            Ok(()) => {
                                // Release only once the monitor accepted the action: a dropped
                                // command must not unload the resident server's memory.
                                if compute_starts(payload)
                                    && let Some(release) = self.release_compute.as_mut()
                                {
                                    // The training worker needs the compute lease and the resident server's memory.
                                    release();
                                }
                                overlay.banner("Applying compute control…".into(), false);
                            }
                            Err(error) => overlay.banner(error.to_string(), true),
                        }
                    } else {
                        overlay.banner(
                            "Compute control is unavailable here; the compute monitor is not running.".into(),
                            true,
                        );
                    }
                    return false;
                }
                if action.starts_with("subagent-open:") || action.starts_with("subagent-hub") {
                    self.next = Some(
                        if action == "subagent-hub"
                            && matches!(self.history.last(), Some(ActiveOverlay::Activity(_)))
                        {
                            "navigate:back".to_owned()
                        } else {
                            action
                        },
                    );
                    return true;
                }
                if let ActiveOverlay::SubagentViewer(viewer) = &mut *overlay
                    && action.starts_with("subagent-")
                {
                    match crate::ui::subagent_model::act(&action, self.live_tasks) {
                        Some(Ok(crate::ui::subagent_model::ActionOutcome::Banner(text))) => {
                            viewer.action_succeeded(text);
                        }
                        Some(Ok(crate::ui::subagent_model::ActionOutcome::Resume {
                            id,
                            message,
                        })) => {
                            self.next = Some(format!("subagent-resume:{id}\n{message}"));
                            return true;
                        }
                        Some(Err(error)) => viewer.action_failed(format!("{error:#}")),
                        None => {}
                    }
                    return false;
                }
                if let ActiveOverlay::Subagents(hub) = &mut *overlay
                    && action.starts_with("subagent-")
                {
                    if let Some(action) = hub.act(&action, self.live_tasks) {
                        self.next = Some(action);
                        return true;
                    }
                    return false;
                }
                if action.starts_with("open:")
                    || action.starts_with("command:")
                    || action.starts_with("test:")
                    || action.starts_with("peers:")
                    || action.starts_with("history-open:")
                    || action == "history-return"
                    || action == "history-more"
                {
                    self.next = Some(action);
                    return true;
                }
            }
        }
        false
    }
}
