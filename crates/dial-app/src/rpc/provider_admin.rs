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
    sync::{Arc, mpsc},
    time::Duration,
};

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
    let (methods, capability) = if generation {
        (
            &["hello", "shutdown", "generate_text"][..],
            "text_generation",
        )
    } else {
        (METHODS, "provider_admin")
    };
    let mut job = super::text_generation::Job::default();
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
