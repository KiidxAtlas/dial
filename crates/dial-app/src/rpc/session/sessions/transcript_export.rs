//! Native RPC transcript export over an owned active-branch journal snapshot.
use std::io::Write;
use std::path::{Component, Path};

use anyhow::{Context, Result};
use dial_protocol::ErrorCode;
use serde_json::{Value, json};

use super::super::framing::{check_keys, coded};
use crate::config::paths::Layout;
use crate::platform::fs as platform_fs;
use crate::storage::session::{JournalSnapshot, Session};

pub(in crate::rpc) struct Request {
    session_id: String,
    name: String,
    html: bool,
}

impl Request {
    pub(in crate::rpc) fn parse(session_id: &str, params: &Value) -> Result<Self> {
        if !params.is_null() {
            check_keys(params, &["format", "path", "session_id"], "export")?;
        }
        if let Some(id) = optional_string(params, "session_id")?
            && id != session_id
        {
            return Err(coded(ErrorCode::Conflict, "the active session changed"));
        }
        let format = optional_string(params, "format")?.unwrap_or("html");
        let html = match format {
            "html" => true,
            "markdown" => false,
            _ => {
                return Err(coded(
                    ErrorCode::InvalidParams,
                    format!("unsupported export format: {format}"),
                ));
            }
        };
        let name = optional_string(params, "path")?.map_or_else(
            || {
                format!(
                    "dial-session-{session_id}.{}",
                    if html { "html" } else { "md" }
                )
            },
            str::to_owned,
        );
        let path = Path::new(&name);
        if name.ends_with(std::path::is_separator)
            || path.file_name().is_none()
            || !path
                .components()
                .all(|part| matches!(part, Component::Normal(_)))
        {
            return Err(coded(
                ErrorCode::InvalidParams,
                "export path must be relative to the project root without '..'",
            ));
        }
        Ok(Self {
            session_id: session_id.to_owned(),
            name,
            html,
        })
    }

    pub(in crate::rpc) fn snapshot(
        self,
        layout: &Layout,
        snapshot: JournalSnapshot,
    ) -> Result<Value> {
        self.write(layout, &snapshot.read()?)
    }

    pub(in crate::rpc) fn write(self, layout: &Layout, session: &Session) -> Result<Value> {
        if session.id() != self.session_id {
            return Err(coded(ErrorCode::Conflict, "the active session changed"));
        }
        let relative = Path::new(&self.name);
        let parent = relative.parent().expect("validated relative path");
        let name = relative.file_name().expect("validated file name");
        let root = layout.project_root.canonicalize()?;
        let parent = root
            .join(parent)
            .canonicalize()
            .context("opening export folder")?;
        let parent = parent.strip_prefix(&root).map_err(|_| {
            coded(
                ErrorCode::InvalidParams,
                "export path must stay inside the project root",
            )
        })?;
        let dir =
            platform_fs::open_beneath(&root, parent, true).context("opening export folder")?;
        let body = session.export_text(layout, self.html)?;
        let mut file = platform_fs::create_new_beneath(&dir, Path::new(name), true)
            .with_context(|| format!("creating export {}", self.name))?;
        file.write_all(body.as_bytes())
            .context("writing session export")?;
        Ok(json!({"path":self.name,"format": if self.html {"html"} else {"markdown"}}))
    }
}

fn optional_string<'a>(params: &'a Value, key: &str) -> Result<Option<&'a str>> {
    params
        .get(key)
        .map(|value| {
            value
                .as_str()
                .filter(|text| !text.is_empty())
                .ok_or_else(|| {
                    coded(
                        ErrorCode::InvalidParams,
                        format!("params.{key} must be a non-empty string"),
                    )
                })
        })
        .transpose()
}
