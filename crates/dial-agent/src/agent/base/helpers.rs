//! Small shared helpers: workspace configuration, text utilities and history thresholds.

use crate::agent::*;

/// Prefix of at most `max` bytes, ending at a UTF-8 boundary.
pub(in crate::agent) fn byte_prefix(text: &str, max: usize) -> &str {
    dial_core::text::truncate_bytes(text, max)
}

pub(in crate::agent) struct CheckpointObserver(pub(in crate::agent) Arc<Checkpoints>);

impl tools::WriteObserver for CheckpointObserver {
    fn before_write(&self, abs: &Path) -> Result<()> {
        self.0.before_write(abs)
    }
    fn scoped(&self, owner: &str) -> Option<Arc<dyn tools::WriteObserver>> {
        Some(Arc::new(WorkerObserver(self.0.clone(), owner.to_owned())))
    }
}

/// Records a worker's writes in the shared checkpoint under the worker's label.
struct WorkerObserver(Arc<Checkpoints>, String);

impl tools::WriteObserver for WorkerObserver {
    fn before_write(&self, abs: &Path) -> Result<()> {
        self.0.before_write_as(abs, &self.1)
    }
    fn scoped(&self, owner: &str) -> Option<Arc<dyn tools::WriteObserver>> {
        Some(Arc::new(WorkerObserver(self.0.clone(), owner.to_owned())))
    }
}

pub(in crate::agent) fn result_clone(report: &TurnReport) -> TurnReport {
    TurnReport {
        text: report.text.clone(),
        outcome: report.outcome,
        steps: report.steps,
        interrupted: report.interrupted,
        trajectory: report.trajectory,
    }
}

pub(in crate::agent) fn configure(
    ws: Workspace,
    config: &Config,
    mode: crate::config::types::EditMode,
    layout: Option<&Layout>,
    checkpoints: Option<Arc<Checkpoints>>,
) -> Result<Workspace> {
    let mut ws = ws
        .with_edit_settings(config.edit.clone())
        .with_ssh_config(config.ssh.clone())
        .with_ssh_hosts(&config.ssh_hosts)
        .with_edit_mode(mode)
        .with_syntax_guard(config.assistance.enabled && config.assistance.syntax_guard);
    if let Some(layout) = layout {
        ws = ws
            .with_edit_blackbox_dir(layout.state_dir.join("edit-blackbox"))
            .with_build_slots(
                &layout.user_dir.join("state/build-slots"),
                config.shell.build_slots,
            );
    }
    if let Some(checkpoints) = checkpoints {
        ws = ws.with_observer(Arc::new(CheckpointObserver(checkpoints)));
    }
    configure_sandbox(ws, config, layout)
}

pub(in crate::agent) fn configure_strict(
    ws: Workspace,
    config: &Config,
    mode: crate::config::types::EditMode,
) -> Result<Workspace> {
    configure_sandbox(
        ws.with_edit_settings(config.edit.clone())
            .with_ssh_config(config.ssh.clone())
            .with_ssh_hosts(&config.ssh_hosts)
            .with_edit_mode(mode),
        config,
        None,
    )
}

pub(in crate::agent) fn configure_sandbox(
    ws: Workspace,
    config: &Config,
    layout: Option<&Layout>,
) -> Result<Workspace> {
    let ws = tools::apply_sandbox_config(
        ws,
        &config.sandbox,
        layout.map(|l| (l.state_dir.as_path(), l.user_dir.as_path())),
    )?;
    Ok(ws.with_shell_config(&config.shell))
}

/// A superseded read is replaced only if no more than this many estimated tokens follow it (or the context is
/// under pressure): replacing one buried deeper would force the provider to prefill everything after it again.
pub(in crate::agent) const CACHE_WARM_SUFFIX_TOKENS: usize = 6_000;
/// Old observation results are dropped under context pressure, except in the newest part of the conversation:
/// a fifth of the window, never less than this, so the model keeps the evidence it is working from right now.
pub(in crate::agent) const PRUNE_PROTECT_MIN_TOKENS: usize = 4_000;
/// Longest search query sent to memory recall, in characters; the store itself refuses queries over 8 KiB.
pub(in crate::agent) const RECALL_QUERY_CHARS: usize = 2_000;

pub fn json_text(text: &str) -> &str {
    let text = text.trim();
    if let Some(body) = text
        .strip_prefix("```json")
        .or_else(|| text.strip_prefix("```"))
    {
        body.trim().strip_suffix("```").unwrap_or(body).trim()
    } else {
        text
    }
}

pub use crate::runtime::presentation::truncate;

pub(in crate::agent) fn looks_like_overflow(error: &anyhow::Error) -> bool {
    crate::llm::errors::is_context_overflow(error)
}

/// A reply that was meant to be a tool call but arrived as text. Two shapes count, both only when
/// the text names an offered tool: a JSON-looking object with `name` and `arguments`/`parameters`
/// (possibly in a code fence, and matched by shape because small models often emit slightly broken
/// ones such as `{{"name": ...}`), or call markup of a dialect `llm::text_tool_calls` reads that it
/// did not lift (the opener list is shared with that module).
pub(in crate::agent) fn looks_like_text_call(text: &str, names: &[String]) -> bool {
    let t = text.trim();
    if t.len() > 8000 {
        return false;
    }
    if crate::llm::mentions_call_markup(t) {
        return names.iter().any(|n| t.contains(n.as_str()));
    }
    let body = t
        .strip_prefix("```")
        .map(|fenced| {
            fenced
                .trim_start_matches(|c: char| c.is_ascii_alphabetic())
                .trim_start()
        })
        .unwrap_or(t);
    body.starts_with('{')
        && (body.contains("\"arguments\"") || body.contains("\"parameters\""))
        && names.iter().any(|n| names_tool(body, n))
}

/// Whether `body` has a `"name"` key whose string value is exactly `tool`, ignoring whitespace
/// around the colon.
fn names_tool(body: &str, tool: &str) -> bool {
    body.match_indices("\"name\"").any(|(at, key)| {
        body[at + key.len()..]
            .trim_start()
            .strip_prefix(':')
            .and_then(|rest| rest.trim_start().strip_prefix('"'))
            .and_then(|rest| rest.strip_prefix(tool))
            .is_some_and(|rest| rest.starts_with('"'))
    })
}

/// Window that history thresholds are planned against: the model window, limited by the operator's
/// absolute history ceiling when the economy policy is on (a ceiling of 0 means no ceiling). Never
/// below 8192 tokens.
pub(in crate::agent) fn capped_window(window: u32, cap: u32, economy: bool) -> u32 {
    if economy && cap > 0 {
        window.min(cap.max(8192))
    } else {
        window
    }
}

#[cfg(test)]
mod history_cap_tests;
#[cfg(test)]
mod text_call_tests;
