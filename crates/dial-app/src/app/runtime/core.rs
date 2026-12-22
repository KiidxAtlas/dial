//! The `App` controller: configuration, session, store and the cached status every surface reads.

use crate::agent::Agent;
use crate::config::paths::Layout;
use crate::config::session_models::SessionModels;
use crate::config::settings_store::{self, Change, Scope};
use crate::config::types::Config;
use crate::platform;
use crate::storage::session::Session;
use crate::storage::store::Store;
use anyhow::{Context, Result, ensure};
use std::cell::RefCell;
use std::fs::File;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

// ---------------------------------------------------------------------------
// Application state. The agent borrows `config` and `store` for its whole lifetime, so changes
// to either are applied between agents (see `drive`).
// ---------------------------------------------------------------------------

pub(in crate::app) struct App {
    pub(in crate::app) layout: Layout,
    pub(in crate::app) config: Config,
    pub(in crate::app) overlay: toml::Table,
    /// This session's own model choices: other processes' model writes never replace them.
    pub(in crate::app) models: RefCell<Option<SessionModels>>,
    pub(in crate::app) store: Option<Store>,
    pub(in crate::app) store_error: Option<String>,
    pub(in crate::app) interrupt: Arc<AtomicBool>,
    pub(in crate::app) compute: RefCell<Option<File>>,
    /// CLI launch overrides applied to every agent built here.
    pub(in crate::app) launch: crate::agent::modes::Launch,
    /// `--add-dir` roots added to every agent built here.
    pub(in crate::app) add_dirs: Vec<std::path::PathBuf>,
    /// Startup mode flags, applied once to the first agent.
    pub(in crate::app) mode_flags: crate::cli::mode_flags::ModeFlags,
    /// The user skipped model setup: agents run without a model until one is picked.
    pub(in crate::app) model_deferred: bool,
}

impl App {
    pub(in crate::app) fn new(
        layout: Layout,
        mut config: Config,
        overlay: toml::Table,
        launch: crate::agent::modes::Launch,
        add_dirs: Vec<std::path::PathBuf>,
        mode_flags: crate::cli::mode_flags::ModeFlags,
    ) -> Result<Self> {
        // Model/tool launch flags are captured into the overlay after the initial config load.
        // Record those initial sources too; reloads already resolve this overlay at the owner.
        for def in crate::config::schema::registry() {
            if crate::config::schema::get(&overlay, def.path).is_some()
                && (config.setting_sources.get(def.path) != Some(&"env") || def.path == "edit.mode")
            {
                config
                    .setting_sources
                    .insert(def.path.to_owned(), "CLI flag");
            }
        }
        let models = Some(SessionModels::capture(
            &settings_store::load_merged(&layout, &overlay).context("reading session settings")?,
        ));
        let mut app = Self {
            layout,
            config: config.for_coding(),
            overlay,
            models: RefCell::new(models),
            store: None,
            store_error: None,
            interrupt: platform::interrupt::install_sigint(),
            compute: RefCell::new(None),
            launch,
            add_dirs,
            model_deferred: false,
            mode_flags,
        };
        app.reopen_store();
        Ok(app)
    }

    pub(in crate::app) fn open_store(config: &Config) -> Result<Store> {
        ensure!(config.improve.enabled, "automatic improvement is disabled");
        Store::open(
            &config.state_dir,
            &config.model,
            &config.use_case,
            &config.harness,
        )
    }

    pub(in crate::app) fn make_agent(&self, session: Session) -> Result<Agent<'_>> {
        let resumed = session.additional_dirs().to_vec();
        let mut serving = self.config.clone();
        if let Some(store) = &self.store {
            crate::learn::improve::apply_pinned_model(&mut serving, store)?;
        }
        if let Some(endpoint) = &serving.endpoint {
            crate::llm::prewarm_origin(&endpoint.base_url);
        }
        let backend = match crate::agent::make_session_backend(&serving, &session) {
            Ok(backend) => backend,
            // Setup was skipped: run the shell without a model until one is picked.
            Err(error) if self.model_deferred => {
                let reason = if serving.model.trim().is_empty() {
                    String::new()
                } else {
                    format!("{error:#}")
                };
                crate::agent::unconfigured_backend(&serving, &reason)
            }
            Err(error) => return Err(error),
        };
        let mut agent = Agent::interactive(
            &self.config,
            backend,
            self.layout.clone(),
            session,
            None,
            self.store.as_ref(),
            self.interrupt.clone(),
        )?;
        agent.set_launch(self.launch.clone())?;
        agent.set_launch_modes(self.mode_flags.advisor, self.mode_flags.external_thinking);
        let mut dirs = self.add_dirs.clone();
        for dir in resumed {
            if !dir.is_dir() {
                eprintln!(
                    "dial: skipping missing workspace directory {}",
                    dir.display()
                );
            } else if !dirs.contains(&dir) {
                dirs.push(dir);
            }
        }
        if !dirs.is_empty() {
            agent.add_workspace_roots(&dirs)?;
            agent.persist_workspace_roots()?;
        }
        Ok(agent)
    }

    /// Session-only capabilities are replaced; explicit terminal launch roots remain available.
    pub(in crate::app) fn swap_agent_session(
        &self,
        agent: &mut Agent<'_>,
        session: Session,
    ) -> Result<Session> {
        let workspace = agent.prepare_session_workspace_with_roots(&session, &self.add_dirs)?;
        Ok(agent.swap_session_prepared(session, workspace))
    }

    /// Commit the authoritative project at the agent-free rebuild boundary.
    pub(in crate::app) fn adopt_project(&mut self, layout: Layout, config: Config) -> bool {
        let changed = self.layout.project_root != layout.project_root;
        self.layout = layout;
        self.adopt(config);
        changed
    }

    /// Adopt a freshly loaded, validated configuration and keep the per-model store in step.
    pub(in crate::app) fn adopt(&mut self, config: Config) {
        self.config = config.for_coding();
        if !self.config.requires_compute_lock()
            && let Some(lock) = self.compute.get_mut().take()
        {
            crate::learn::compute::clear_owner(&self.layout.user_dir);
            let _ = std::fs::File::unlock(&lock);
        }
        self.reopen_store();
    }

    fn reopen_store(&mut self) {
        // Coding opens the learning store only for "Teach this model"; everything else enters
        // learning through explicit improvement operations.
        self.store = None;
        self.store_error = None;
        if self.config.teaching() {
            match Self::open_store(&self.config) {
                Ok(store) => self.store = Some(store),
                Err(error) => self.store_error = Some(format!("{error:#}")),
            }
        }
    }

    /// The effective configuration as the files and the command-line flags define it right now,
    /// keeping this session's own model choices.
    pub(crate) fn reload(&self) -> Result<Config> {
        settings_store::load_session_config(
            &self.layout,
            &self.overlay,
            self.models.borrow().as_ref(),
        )
    }

    /// Persist a settings write made in this session. Model keys it writes (or the model `role`
    /// it assigns) become this session's model choice; other sessions keep their own.
    pub(crate) fn save_settings(
        &self,
        scope: Scope,
        changes: &[Change],
        role: Option<&str>,
    ) -> Result<()> {
        match role {
            Some(role) => settings_store::save_model_config(&self.layout, scope, changes, role)?,
            None => settings_store::save_config(&self.layout, scope, changes)?,
        };
        self.adopt_settings(changes, role)
    }

    /// Persist provider reset and replace this session's pinned provider definition too.
    pub(crate) fn reset_provider(&self, scope: Scope, id: &str) -> Result<()> {
        settings_store::reset_provider(&self.layout, scope, id)?;
        self.adopt_settings(
            &[Change::Remove {
                path: format!("providers.{id}"),
            }],
            None,
        )
    }

    pub(crate) fn save_settings_checked(
        &self,
        scope: Scope,
        changes: &[Change],
        check: impl Fn(&Config) -> Result<()>,
    ) -> Result<()> {
        settings_store::save_config_checked(&self.layout, scope, changes, &self.overlay, check)?;
        self.adopt_settings(changes, None)
    }

    /// Project check-list edit through the shared owner (`checks::add_project` or `remove_project`,
    /// atomic under the settings locks), then the same model adoption a settings save performs.
    pub(crate) fn save_project_checks(
        &self,
        edit: impl FnOnce(&Layout) -> Result<Config>,
    ) -> Result<()> {
        let config = edit(&self.layout)?;
        let applied = crate::checks::saved_change(&config)?;
        self.adopt_settings(std::slice::from_ref(&applied), None)
    }

    pub(crate) fn save_reviewed_model_settings(
        &self,
        review: &settings_store::ModelConfigReview,
    ) -> Result<()> {
        settings_store::save_reviewed_model_config(&self.layout, review)?;
        self.adopt_settings(review.changes(), review.role())
    }

    fn adopt_settings(&self, changes: &[Change], role: Option<&str>) -> Result<()> {
        if let Some(models) = self.models.borrow_mut().as_mut() {
            let merged = settings_store::load_merged(&self.layout, &self.overlay)
                .context("settings saved, but this session could not re-read them")?;
            models.adopt_paths(
                &merged,
                changes.iter().map(|change| match change {
                    Change::Set { path, .. }
                    | Change::Insert { path, .. }
                    | Change::Remove { path } => path.as_str(),
                }),
            );
            if let Some(role) = role {
                models.adopt_role(&merged, role);
            }
        }
        Ok(())
    }

    /// The directory layout this session runs in.
    pub(crate) fn layout(&self) -> &Layout {
        &self.layout
    }

    pub(in crate::app) fn release_idle_compute(&self, agent: &mut Agent<'_>) -> bool {
        if !agent.release_idle_models() {
            return false;
        }
        self.unlock_idle_compute();
        true
    }

    pub(in crate::app) fn unlock_idle_compute(&self) {
        // Stop model processes before allowing the training worker to load its weights.
        if let Some(lock) = self.compute.borrow_mut().take() {
            crate::learn::compute::clear_owner(&self.layout.user_dir);
            // Closing only our descriptor can leave the lock alive in a duplicate inherited
            // during a concurrent process spawn. Explicitly release the shared lock first.
            let _ = std::fs::File::unlock(&lock);
        }
    }
}
