//! Eval preludes: host capabilities that eval cells call as `__dial_prelude__(name, params)`.
//!
//! Each prelude ships JS and Python sources installed into the cell runtime once per registry
//! generation. JS sources are evaluated in the shared REPL realm, so they must declare globals with
//! `var`, function declarations or `globalThis.x = …` so a reinstall never redeclares a lexical binding.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use parking_lot::RwLock;
use serde_json::{Value, json};

use crate::tools::ToolOutput;
use crate::tools::integrations::ext::ToolCallback;

pub struct PreludeDef {
    pub name: &'static str,
    pub js: &'static str,
    pub py: &'static str,
}

/// Tool dispatch scoped to one prelude call. Calls made through it run the calling cell's
/// `ToolContext` gates (approvals, mutation authorizer, native-effect interception).
pub struct PreludeCall<'a> {
    dispatch: &'a mut dyn FnMut(ToolCallback) -> Result<ToolOutput, String>,
}

impl PreludeCall<'_> {
    pub fn tool(&mut self, name: &str, arguments: Value) -> Result<Value, String> {
        let output = (self.dispatch)(ToolCallback::Call {
            name: name.to_owned(),
            arguments,
        })?;
        if output.is_error {
            return Err(output.text);
        }
        Ok(output.data.unwrap_or_else(|| json!(output.text)))
    }
}

pub type PreludeHandler =
    Arc<dyn Fn(Value, &mut PreludeCall<'_>) -> anyhow::Result<Value> + Send + Sync>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreludeLanguage {
    Js,
    Python,
}

/// Controller-selected launcher for this persistent namespace, independent of cell output.
#[derive(Clone, Copy, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum EvalBackend {
    Node,
    QuickJs,
    Python,
}

impl EvalBackend {
    pub(crate) fn language(self) -> PreludeLanguage {
        match self {
            Self::Node | Self::QuickJs => PreludeLanguage::Js,
            Self::Python => PreludeLanguage::Python,
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum PreludeMode {
    Portable,
    ExtensionsOnly,
}

struct Entry {
    def: PreludeDef,
    handler: PreludeHandler,
}

static REGISTRY: RwLock<Vec<Entry>> = RwLock::new(Vec::new());
static GENERATION: AtomicU64 = AtomicU64::new(0);

/// Registers a prelude. A later registration with the same name replaces the earlier one in place.
pub fn register_prelude(def: PreludeDef, handler: PreludeHandler) {
    let mut registry = REGISTRY.write();
    match registry.iter().position(|entry| entry.def.name == def.name) {
        Some(index) => registry[index] = Entry { def, handler },
        None => registry.push(Entry { def, handler }),
    }
    GENERATION.fetch_add(1, Ordering::AcqRel);
}

/// Portable helpers followed by registered preludes in `language`.
pub fn prelude_source_for(language: PreludeLanguage) -> String {
    prelude_source_for_mode(language, PreludeMode::Portable)
}

pub(crate) fn prelude_source_for_mode(language: PreludeLanguage, mode: PreludeMode) -> String {
    let registry = REGISTRY.read();
    let (separator, mut sources): (&str, Vec<&'static str>) = match language {
        PreludeLanguage::Js => ("\n", registry.iter().map(|entry| entry.def.js).collect()),
        PreludeLanguage::Python => ("\n\n", registry.iter().map(|entry| entry.def.py).collect()),
    };
    if matches!(mode, PreludeMode::Portable) {
        sources.insert(
            0,
            match language {
                PreludeLanguage::Js => include_str!("eval/portable.js"),
                PreludeLanguage::Python => include_str!("eval/portable.py"),
            },
        );
        if matches!(language, PreludeLanguage::Js) {
            sources.insert(0, include_str!("eval/binary.js"));
        }
    }
    sources
        .into_iter()
        .map(str::trim)
        .filter(|source| !source.is_empty())
        .collect::<Vec<_>>()
        .join(separator)
}

/// Text a cell prints through `__dial_display__`. Each cell owns its buffer, so a cell moved to the
/// background keeps its display output in its job.
#[derive(Default)]
pub(crate) struct DisplayBuffer {
    text: parking_lot::Mutex<String>,
    checks: parking_lot::Mutex<Vec<Value>>,
}

impl DisplayBuffer {
    /// Appends one display entry; text without a trailing newline gets one.
    pub(crate) fn push(&self, text: &str) {
        let mut buffer = self.text.lock();
        buffer.push_str(text);
        if !text.ends_with('\n') {
            buffer.push('\n');
        }
    }

    pub(crate) fn take(&self) -> String {
        std::mem::take(&mut *self.text.lock())
    }

    pub(crate) fn checks(&self) -> Vec<Value> {
        self.checks.lock().clone()
    }
}

pub(crate) fn generation() -> u64 {
    GENERATION.load(Ordering::Acquire).saturating_add(1)
}

pub(crate) fn invoke(
    name: &str,
    parameters: Value,
    dispatch: &mut dyn FnMut(ToolCallback) -> Result<ToolOutput, String>,
) -> Result<Value, String> {
    let handler = REGISTRY
        .read()
        .iter()
        .find(|entry| entry.def.name == name)
        .map(|entry| entry.handler.clone())
        .ok_or_else(|| format!("Eval prelude \"{name}\" is not enabled in the current session."))?;
    let mut call = PreludeCall { dispatch };
    handler(parameters, &mut call).map_err(|error| format!("{error:#}"))
}

/// Answers the `prelude` and `display` bridge callbacks; `None` for any other callback kind.
pub(crate) fn bridge_reply(
    request: &Value,
    backend: Option<EvalBackend>,
    workspace: Option<&crate::tools::Workspace>,
    display: &DisplayBuffer,
    dispatch: &mut dyn FnMut(ToolCallback) -> Result<ToolOutput, String>,
) -> Option<Result<Value, String>> {
    match request.get("callback").and_then(Value::as_str)? {
        "check" => {
            let Some(name) = request["name"]
                .as_str()
                .filter(|name| !name.is_empty() && name.len() <= 200)
            else {
                return Some(Err(
                    "check needs a nonempty name of at most 200 bytes".into()
                ));
            };
            let Some(passed) = request["passed"].as_bool() else {
                return Some(Err("check condition must be a boolean".into()));
            };
            let Some(backend) = backend else {
                return Some(Err("check requires a live Eval backend".into()));
            };
            let mut check = json!({"name":name,"passed":passed,"runtime":backend});
            if let Some(source) = request.get("source") {
                if name.trim().is_empty() || name.chars().any(char::is_control) {
                    return Some(Err("source-bound check names must contain visible text and no control characters".into()));
                }
                match super::eval::checks::confirm_source(
                    source,
                    workspace,
                    &mut PreludeCall { dispatch },
                ) {
                    Ok(source) => check["source"] = source,
                    Err(error) => {
                        // A caught negative assertion still failed, even if its source was stale.
                        if !passed {
                            display.checks.lock().push(check);
                        }
                        return Some(Err(error));
                    }
                }
            }
            if let Some(detail) = super::eval::check_observation(request) {
                check["observation"] = detail;
            }
            display.checks.lock().push(check);
            Some(Ok(json!({"text":name,"data":null,"is_error":!passed})))
        }
        "prelude" => {
            let Some(name) = request.get("name").and_then(Value::as_str) else {
                return Some(Err("malformed prelude name".into()));
            };
            let parameters = request.get("parameters").cloned().unwrap_or(Value::Null);
            Some(Ok(match invoke(name, parameters, dispatch) {
                Ok(data) => json!({"text":"","data":data,"is_error":false}),
                Err(text) => json!({"text":text,"data":null,"is_error":true}),
            }))
        }
        "display" => {
            let text = request
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or_default();
            display.push(text);
            Some(Ok(json!({"text":"","data":null,"is_error":false})))
        }
        _ => None,
    }
}

#[cfg(test)]
mod computer_tests;
#[cfg(test)]
mod portable_tests;
