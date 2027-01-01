//! Dedicated provider stdio frontends (authentication or isolated inference). It neither constructs an agent nor acquires a session journal.
//! The normal configuration and credential owners still authorize and perform authentication.

use super::{Envelope, Hello, MAX_REQUEST, Sender, auth, read_stdio};
use crate::config::{
    paths::Layout,
    settings_store::{self, Scope},
    types::Config,
};
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Duration,
};

mod user_tools;

const METHODS: &[&str] = &[
    "hello",
    "shutdown",
    "auth_providers",
    "login",
    "mcp_login",
    "auth_code",
    "auth_cancel",
    "logout",
    "remove_api_key",
];

/// Settings without a project: only the user-level `providers` table, the default model and added
/// connectors (see [`user_tools`]) can be reached here, and `list_models` only refreshes (a connection test).
const ENDPOINT_METHODS: &[&str] = &[
    "get_settings",
    "set_setting",
    "reset_setting",
    "list_models",
];

/// Answers one [`ENDPOINT_METHODS`] request. `list_models` probes servers, so it answers from its
/// own thread and sign-in stays responsive.
fn endpoint_request(
    out: &Sender,
    layout: &Layout,
    scanning: &Arc<AtomicBool>,
    load_config: impl FnOnce() -> Result<Config>,
    method: &str,
    id: &Value,
    params: &Value,
) -> Result<()> {
    let refuse = |message: &str| super::coded(super::ErrorCode::InvalidParams, message);
    // Also hides the text of a configuration error, which can quote a credential.
    let config = load_config()?;
    if method == "list_models" {
        if params["refresh"] != true {
            return Err(refuse(
                "provider setup only lists models with refresh: true",
            ));
        }
        let provider = match &params["provider"] {
            Value::Null => None,
            Value::String(provider) if !provider.is_empty() => Some(provider.clone()),
            _ => return Err(refuse("provider must be a non-empty string")),
        };
        if scanning.swap(true, Ordering::SeqCst) {
            return Err(super::coded(
                super::ErrorCode::Busy,
                "a connection test is already running",
            ));
        }
        let (out, layout, id) = (out.clone(), layout.clone(), id.clone());
        let scanning = scanning.clone();
        std::thread::spawn(move || {
            let provider = provider.as_deref();
            let (checked, found) =
                super::models::refresh_and_check(&layout, &config, None, provider);
            let models = super::models::chat_list(
                &config,
                &config.selection(),
                &layout.user_dir,
                provider,
                Some(&found),
            );
            scanning.store(false, Ordering::SeqCst);
            out.result(&id, Ok(json!({"models": models, "checked": checked})));
        });
        return Ok(());
    }
    let key = params["key"].as_str().unwrap_or_default();
    let endpoint = key
        .strip_prefix("providers.")
        .is_some_and(|id| !id.is_empty());
    if !(endpoint || method == "get_settings" && key == "providers") {
        return Err(refuse(
            "provider setup only changes providers.<id>, mcp.<name> and the default model",
        ));
    }
    if super::settings::scope(params)? != Scope::Global {
        return Err(refuse("open the project to change its own endpoints"));
    }
    // The working folder is not an open project, so its saved settings must not show as the user's.
    if settings_store::load_layer(layout, Scope::Project)
        .map_or(true, |project| project.contains_key("providers"))
    {
        return Err(refuse(
            "This folder has its own saved endpoints. Open it as a project to change them",
        ));
    }
    let reply = match method {
        "get_settings" => super::settings::get(layout, params),
        "set_setting" => super::settings::set(layout, params),
        _ => super::settings::reset(layout, params),
    }?;
    out.result(id, Ok(reply));
    Ok(())
}

/// Serve provider setup over the launching client's pipes. Without an explicitly selected
/// workspace, only user settings apply even if the process happens to start inside a project.
pub fn run(cwd: &Path, workspace: bool) -> Result<()> {
    serve(cwd, workspace, false)
}

/// Keep generation off both the credential-only connection and the session actor.
pub fn run_text_generation(cwd: &Path) -> Result<()> {
    serve(cwd, false, true)
}

fn serve(cwd: &Path, workspace: bool, generation: bool) -> Result<()> {
    let layout = Layout::discover(cwd)?;
    if workspace {
        layout.ensure_project_outside_storage()?;
    }
    let load_config = || {
        let read = || {
            let empty = toml::Table::new();
            if workspace {
                return settings_store::load_config(&layout, &empty);
            }
            let global = settings_store::load_layer(&layout, Scope::Global)?;
            Config::from_layers(&layout, &global, &empty, &empty)
        };
        // A TOML error can include the offending line, which may contain a credential.
        read().map_err(|_| {
            super::coded(
                super::ErrorCode::InvalidParams,
                "Could not load saved provider settings",
            )
        })
    };
    let writer = crate::output::StdoutWriter::new().context("opening provider setup stdout")?;
    let out = Sender::new(writer, None, Envelope::default());
    let frames = read_stdio(MAX_REQUEST)?;
    let state = Arc::new(auth::AuthState::default());
    // With a project open, its own engine edits endpoints: it knows both saved layers.
    let endpoints = !generation && !workspace;
    let (methods, capability) = if generation {
        (
            vec!["hello", "shutdown", "generate_text"],
            "text_generation",
        )
    } else {
        let (settings, tools) = if endpoints {
            (ENDPOINT_METHODS, user_tools::METHODS)
        } else {
            (&[][..], &[][..])
        };
        ([METHODS, settings, tools].concat(), "provider_admin")
    };
    let mut job = super::text_generation::Job::default();
    let scanning = Arc::new(AtomicBool::new(false));
    // Made on first use: most setup connections only sign in.
    let mut tools: Option<user_tools::UserTools> = None;
    out.emit(json!({
        "event":"ready",
        "protocol_version": super::PROTOCOL_VERSION,
        "supported_protocol_versions": super::SUPPORTED_PROTOCOL_VERSIONS,
        "methods": methods,
        "capabilities": [capability],
        "limits": {"max_request_bytes": MAX_REQUEST},
    }));
    let result = (|| -> Result<()> {
        while !out.unavailable() {
            let frame = match frames.recv_timeout(Duration::from_millis(50)) {
                Ok(Ok(Some(frame))) => frame,
                Ok(Ok(None)) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Ok(Err(error)) => return Err(error.into()),
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
            };
            if out.unavailable() {
                break;
            }
            let frame = match frame {
                Ok(frame) if frame.is_empty() => continue,
                Ok(frame) => frame,
                Err(message) => {
                    out.protocol_error(message, false);
                    continue;
                }
            };
            let Ok(request) = serde_json::from_slice::<Value>(&frame) else {
                out.protocol_error("invalid provider setup JSON request", true);
                continue;
            };
            let id = &request["id"];
            if !id.is_number() && !id.is_string() {
                out.protocol_error("provider setup request id required", false);
                continue;
            }
            let params = &request["params"];
            match request["method"].as_str().unwrap_or_default() {
                "hello" => out.result(
                    id,
                    Hello::parse(params, false).and_then(|hello| {
                        out.negotiate(&hello)?;
                        Ok(hello.reply())
                    }),
                ),
                "shutdown" => {
                    state.cancel_active();
                    out.result(id, Ok(json!({"closing":true})));
                    break;
                }
                "generate_text" if generation => {
                    if let Err(error) = job.start(&out, id, params, load_config) {
                        out.result(id, Err(error));
                    }
                }
                method
                    if endpoints
                        && (user_tools::METHODS.contains(&method)
                            || user_tools::owns_setting(method, params)) =>
                {
                    let answer = match &tools {
                        Some(_) => Ok(()),
                        None => user_tools::UserTools::new(&layout.user_dir)
                            .map(|made| tools = Some(made)),
                    }
                    .and_then(|()| {
                        tools.as_ref().map_or(Ok(()), |tools| {
                            tools.request(&state, &out, method, id, params)
                        })
                    });
                    if let Err(error) = answer {
                        out.result(id, Err(error));
                    }
                }
                method if endpoints && ENDPOINT_METHODS.contains(&method) => {
                    if let Err(error) =
                        endpoint_request(&out, &layout, &scanning, load_config, method, id, params)
                    {
                        out.result(id, Err(error));
                    }
                }
                method if !generation && METHODS.contains(&method) => {
                    auth::setup_request(
                        &state,
                        &out,
                        &layout.user_dir,
                        load_config,
                        method,
                        id,
                        params,
                    );
                }
                _ => out.result(id, Err(super::unknown_method())),
            }
        }
        Ok(())
    })();
    state.cancel_active();
    drop(job);
    out.writer.disconnect();
    result?;
    if let Some(error) = out.writer.failure() {
        return Err(error).context("provider setup stdout failed");
    }
    Ok(())
}
