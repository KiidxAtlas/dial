//! Connectors, skills and the default model for provider setup without a project.
//!
//! The process usually starts in the home folder, which can hold its own `.dial` or `.claude`
//! directory. These requests therefore run against an empty temporary folder as the project, so
//! nothing there is shown as the user's own, and every change is saved for all projects.
use super::super::{ErrorCode, Sender, auth, coded, settings};
use crate::config::{
    paths::Layout,
    settings_store::{self, Scope},
    types::Config,
};
use crate::rpc::{
    features::skills::{self, SkillJobs},
    host::extensions::{self, ExtensionJobs},
};
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::{path::Path, sync::Arc};

pub(super) const METHODS: &[&str] = &[
    "list_extensions",
    "extension_action",
    "list_skills",
    "skill_action",
    "mcp_logout",
    "set_settings",
];

pub(super) struct UserTools {
    layout: Layout,
    extensions: Arc<ExtensionJobs>,
    skills: Arc<SkillJobs>,
    /// Removed on drop; `layout` points here.
    _folder: tempfile::TempDir,
}

/// Whether this settings request belongs here rather than to the custom endpoints.
pub(super) fn owns_setting(method: &str, params: &Value) -> bool {
    match params["key"].as_str() {
        Some("provider" | "model") => method == "get_settings",
        Some("skills.max_hints") => {
            matches!(method, "get_settings" | "set_setting" | "reset_setting")
        }
        // One whole server, as the "add your own" form saves it. Reading one could show its secrets.
        Some(key) => {
            method == "set_setting"
                && key
                    .strip_prefix("mcp.")
                    .is_some_and(|name| !name.is_empty() && !name.contains('.'))
        }
        None => false,
    }
}

impl UserTools {
    pub(super) fn new(user_dir: &Path) -> Result<Self> {
        let folder = tempfile::Builder::new()
            .prefix("dial-setup-")
            .tempdir()
            .context("creating a temporary setup folder")?;
        Ok(Self {
            layout: Layout::with_user_dir(folder.path(), user_dir.to_path_buf())?,
            extensions: Arc::default(),
            skills: Arc::default(),
            _folder: folder,
        })
    }

    fn config(&self) -> Result<Config> {
        let empty = toml::Table::new();
        settings_store::load_layer(&self.layout, Scope::Global)
            .and_then(|global| Config::from_layers(&self.layout, &global, &empty, &empty))
            // A TOML error can include the offending line, which may contain a credential.
            .map_err(|_| coded(ErrorCode::InvalidParams, "Could not load saved settings"))
    }

    /// Answers one [`METHODS`] or [`owns_setting`] request. Changes answer from their own thread.
    pub(super) fn request(
        &self,
        auth_state: &auth::AuthState,
        out: &Sender,
        method: &str,
        id: &Value,
        params: &Value,
    ) -> Result<()> {
        let refuse = |message: &str| coded(ErrorCode::InvalidParams, message);
        let config = self.config()?;
        let reply = match method {
            "list_extensions" => {
                extensions::list(&self.layout, &config, params["status_only"] == true)
            }
            "extension_action" => {
                if settings::scope(params)? != Scope::Global {
                    return Err(refuse("open the project to change its own connectors"));
                }
                let intent = &params["intent"];
                if matches!(
                    intent["op"].as_str(),
                    Some("install_curated_mcp" | "install_mcp")
                ) && intent["id"].as_str().is_some_and(|id| {
                    crate::tools::integrations::mcp::catalog::saves_project_path(id.trim())
                }) {
                    return Err(refuse(
                        "This connector works on one project's files. Open that project to install it",
                    ));
                }
                return extensions::start(&self.extensions, out, &self.layout, config, id, params);
            }
            "list_skills" => skills::list(&self.layout, &config.skills.registries, params)?,
            "skill_action" => {
                if !matches!(&params["scope"], Value::Null)
                    && params["scope"].as_str() != Some("user")
                {
                    return Err(refuse("open the project to change its own skills"));
                }
                let mut params = params.clone();
                if let Some(fields) = params.as_object_mut() {
                    fields.insert("scope".into(), json!("user"));
                }
                let registries = config.skills.registries;
                return skills::start(&self.skills, out, &self.layout, registries, id, &params);
            }
            "mcp_logout" => {
                auth::ensure_v2(out)?;
                auth::mcp_logout(auth_state, &self.layout.user_dir, params)?
            }
            "set_settings" => {
                // A model ID only means something with its provider, so they are saved together.
                let complete = params["values"].as_object().is_some_and(|values| {
                    values.len() == 2
                        && ["provider", "model"].iter().all(|key| {
                            values
                                .get(*key)
                                .and_then(Value::as_str)
                                .is_some_and(|value| !value.trim().is_empty())
                        })
                });
                if !complete || settings::scope(params)? != Scope::Global {
                    return Err(refuse(
                        "provider setup only saves provider and model together, for every project",
                    ));
                }
                settings::set_many(&self.layout, params)?
            }
            _ => {
                if settings::scope(params)? != Scope::Global {
                    return Err(refuse("open the project to change its own settings"));
                }
                match method {
                    "get_settings" => settings::get(&self.layout, params),
                    "reset_setting" => settings::reset(&self.layout, params),
                    _ => settings::set(&self.layout, params),
                }?
            }
        };
        out.result(id, Ok(reply));
        Ok(())
    }
}
