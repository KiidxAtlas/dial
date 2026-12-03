//! Overlay state: the active overlay, its destinations, and the streaming job that feeds it.

use crate::app::overlay::auth::AuthJob;
use crate::config::types::Config;
use crate::llm::model_config::ModelSelection;
use crate::tools::ext::JobEntry;
use crate::ui::keys::Keymap;
use crate::ui::overlay::compute::ComputeOverlay;
use crate::ui::overlay::jobs::JobRow;
use crate::ui::overlay::models::ModelOverlay;
use crate::ui::overlay::palette::{ChoiceSpec, PaletteOverlay};
use crate::ui::overlay::providers::ProviderOverlay;
use crate::ui::overlay::settings::SettingsOverlay;
use crate::ui::overlay::shortcuts::ShortcutOverlay;
use crate::ui::overlay::{DrawCtx, OverlayEvent};
use crossterm::event::Event;
use std::time::Instant;

pub(in crate::app) mod activity;
pub(in crate::app) mod apply;
pub(in crate::app) mod auth;
pub(in crate::app) mod backup;
pub(in crate::app) mod compute;
pub(in crate::app) mod env;
pub(in crate::app) mod run;
pub(in crate::app) mod settings;

/// Panel rows for the background jobs one owner view lists. Every job panel (the activity attention
/// projection, the overlay refresh and the frozen prompt snapshot) builds its rows here, so the
/// fields and the session mode agree everywhere.
pub(in crate::app) fn job_rows(jobs: Vec<JobEntry>) -> Vec<JobRow> {
    jobs.into_iter()
        .map(|job| JobRow {
            name: job.name,
            command: job.command,
            status: job.status,
            process_outcome: job.process_outcome,
            running: job.running,
            stop_requested: job.stop_requested,
            terminal: job.terminal,
            mode: "session".into(),
        })
        .collect()
}

/// A background cycle or training run this shell started. Its finish is noted once.
pub(super) struct ImproveWatch {
    pub(super) state_dir: std::path::PathBuf,
    pub(super) started: u64,
    pub(super) checked: Instant,
}

pub(super) enum Which {
    Palette,
    Controls,
    ToolEvidence,
    ToolEvidenceCall(String),
    Choice(Box<ChoiceSpec>),
    Activity(activity::ActivityTab),
    Compute,
    Improve,
    Jobs,
    Job(String),
    Subagents,
    ModelDownloads,
    ModelMemory,
    SubagentsActivity,
    SubagentViewer {
        id: String,
        entry: Option<usize>,
        from_hub: bool,
    },
    Extensions,
    ExtensionsTab(crate::ui::overlay::extensions::model::Tab),
    Stats(String),
    Settings,
    LearningSettings,
    LearningModels,
    ModelSettings,
    SelectedModelSettings(ModelSelection),
    /// Open the canonical settings editor at a known configuration path.
    SettingsAt(String),
    ImageSettings,
    ContextDefaults,
    BackupModels,
    HistorySearch(crate::ui::overlay::history_search::HistorySearchOverlay),
    Models,
    ModelRoles,
    ModelRole(String),
    Providers,
    Shortcuts,
    /// `/peers`: the board, built from the agent before the panel opens.
    Peers(Box<crate::app::commands::peers::PeersPanel>),
    Git {
        root: std::path::PathBuf,
        revision: String,
        /// `/git repo <folder>`: a nested repository of the project, chosen by the user.
        folder: Option<String>,
    },
}

/// `subagent-open:<id>[#<entry>]` from the hub: the worker's transcript, scrolled to the entry.
pub(super) fn subagent_viewer_destination(action: &str) -> Option<Which> {
    let rest = action.strip_prefix("subagent-open:")?;
    let (id, entry) = match rest.split_once('#') {
        Some((id, entry)) => (id, entry.parse().ok()),
        None => (rest, None),
    };
    Some(Which::SubagentViewer {
        id: id.to_owned(),
        entry,
        from_hub: true,
    })
}

/// Overlay navigation uses the same destinations while idle and during work.
pub(super) fn overlay_destination(action: &str) -> Option<Which> {
    // These choice-list values are internal navigation, not terminal slash commands.
    let evidence = action
        .strip_prefix("command:/open:tool-evidence")
        .or_else(|| action.strip_prefix("open:tool-evidence"));
    if let Some(rest) = evidence {
        return if rest.is_empty() {
            Some(Which::ToolEvidence)
        } else {
            rest.strip_prefix(':')
                .and_then(|id| serde_json::from_str::<String>(id).ok())
                .map(Which::ToolEvidenceCall)
        };
    }
    if let Some(path) = action.strip_prefix("open:settings:") {
        return crate::config::schema::registry()
            .iter()
            .any(|def| def.path == path)
            .then(|| Which::SettingsAt(path.to_owned()));
    }
    if let Some(role) = action.strip_prefix("open:role:") {
        return crate::llm::model_config::ROLES
            .iter()
            .any(|(id, _)| *id == role)
            .then(|| Which::ModelRole(role.to_owned()));
    }
    if let Some(selection) = action.strip_prefix("open:model-settings:") {
        return serde_json::from_str(selection)
            .ok()
            .map(Which::SelectedModelSettings);
    }
    if let Some(name) = action.strip_prefix("open:process:") {
        return serde_json::from_str(name).ok().map(Which::Job);
    }
    if let Some(tab) = action
        .strip_prefix("open:activity:")
        .and_then(activity::ActivityTab::parse)
    {
        return Some(tab.destination());
    }
    match action {
        "open:models" => Some(Which::Models),
        "open:roles" => Some(Which::ModelRoles),
        "open:providers" => Some(Which::Providers),
        "open:settings" => Some(Which::Settings),
        "open:model-settings" => Some(Which::ModelSettings),
        "open:backup-models" => Some(Which::BackupModels),
        "open:context-defaults" => Some(Which::ContextDefaults),
        "open:shortcuts" => Some(Which::Shortcuts),
        "open:compute" => Some(Which::Compute),
        "open:improve" => Some(Which::Improve),
        "open:improve-settings" => Some(Which::LearningSettings),
        "open:improve-models" => Some(Which::LearningModels),
        "open:extensions" => Some(Which::Extensions),
        "subagent-hub" => Some(Which::Subagents),
        "subagent-hub:activity" => Some(Which::SubagentsActivity),
        _ => subagent_viewer_destination(action),
    }
}

/// Work navigation is identical while idle and while a turn is running.
pub(super) fn work_panel(name: &str, args: &str) -> Option<Which> {
    if name == "activity" {
        return activity::ActivityTab::parse(args).map(activity::ActivityTab::destination);
    }
    if args.is_empty() {
        match name {
            "schedule" => return Some(Which::Activity(activity::ActivityTab::Schedule)),
            "queue" => return Some(Which::Activity(activity::ActivityTab::Queue)),
            _ => {}
        }
    }
    if !args.is_empty() {
        return None;
    }
    match name {
        "workers" | "agents" | "jobs" | "hub" => Some(Which::Subagents),
        "processes" | "bg" => Some(Which::Jobs),
        "compute" => Some(Which::Compute),
        _ => None,
    }
}

#[derive(Default)]
pub(super) struct OverlayOutcome {
    pub(super) verify_lora: Option<ModelSelection>,
    /// The effective config after the last successful change made inside the overlay.
    pub(super) latest: Option<Config>,
    /// A request from inside the overlay to open another one (`open:models`, `open:providers`, …).
    pub(super) next: Option<String>,
}

pub(super) enum ActiveOverlay {
    Activity(Box<activity::ActivityOverlay>),
    Palette(PaletteOverlay),
    Compute(ComputeOverlay),
    Improve(Box<crate::ui::overlay::improve::ImproveOverlay>),
    Extensions(Box<crate::ui::overlay::extensions::ExtensionsOverlay>),
    Stats(Box<crate::ui::overlay::stats::StatsOverlay>),
    Settings(Box<SettingsOverlay>),
    ModelSettings(Box<crate::ui::overlay::model_settings::ModelSettingsOverlay>),
    BackupModels(Box<backup::BackupOverlay>),
    HistorySearch(Box<crate::ui::overlay::history_search::HistorySearchOverlay>),
    ImageSettings(Box<crate::ui::overlay::image_settings::ImageSettingsOverlay>),
    Models(Box<ModelOverlay>),
    Providers(ProviderOverlay),
    Shortcuts(ShortcutOverlay),
    Git(Box<crate::ui::overlay::git::GitOverlay>),
    Subagents(Box<crate::ui::subagent_hub::SubagentHub>),
    SubagentViewer(Box<crate::ui::overlay::subagent_viewer::SubagentViewer>),
    Jobs(Box<crate::ui::overlay::jobs::JobsOverlay>),
    Peers(Box<crate::ui::overlay::peers::PeersOverlay>),
}

impl ActiveOverlay {
    /// Retain browser drill-down state, not sibling Activity tabs or live worker editors
    /// whose drop flushes a shared draft.
    pub(super) fn retains_navigation(&self, action: &str) -> bool {
        matches!(
            self,
            Self::Settings(_)
                | Self::Models(_)
                | Self::Providers(_)
                | Self::Palette(_)
                | Self::Shortcuts(_)
        ) || matches!(self, Self::Activity(activity) if activity.tab == activity::ActivityTab::Attention)
            && !action.starts_with("open:activity:")
    }

    /// The panel's name for the terminal title, matching the name its border shows.
    pub(super) fn title(&self) -> &'static str {
        match self {
            Self::Activity(_) => "Activity",
            Self::Palette(_) => "Commands",
            Self::Compute(_) => "Compute & background work",
            Self::Improve(_) => "Improve",
            Self::Extensions(_) => "Extensions",
            Self::Stats(panel) => panel.title(),
            Self::Settings(_) => "Settings",
            Self::ModelSettings(_) => "Model settings",
            Self::BackupModels(_) => "Backup models",
            Self::HistorySearch(_) => "Search history",
            Self::ImageSettings(_) => "Image settings",
            Self::Models(_) => "Models",
            Self::Providers(_) => "Providers",
            Self::Shortcuts(_) => "Keyboard shortcuts",
            Self::Git(_) => "Git",
            Self::Subagents(_) => "Workers",
            Self::SubagentViewer(_) => "Worker",
            Self::Jobs(_) => "Background processes",
            Self::Peers(_) => "Project peers",
        }
    }
    pub(super) fn content_mut(&mut self) -> &mut Self {
        match self {
            Self::Activity(activity) => activity.panel.content_mut(),
            _ => self,
        }
    }

    pub(super) fn draw(&mut self, frame: &mut ratatui::Frame, ctx: &DrawCtx) {
        match self {
            Self::Activity(o) => o.draw(frame, ctx),
            Self::Palette(o) => o.draw(frame, ctx),
            Self::Settings(o) => o.draw(frame, ctx),
            Self::ModelSettings(o) => o.draw(frame, ctx),
            Self::BackupModels(o) => o.draw(frame, ctx),
            Self::HistorySearch(o) => o.draw(frame, ctx),
            Self::ImageSettings(o) => o.draw(frame, ctx),
            Self::Compute(o) => o.draw(frame, ctx),
            Self::Improve(o) => o.draw(frame, ctx),
            Self::Extensions(o) => o.draw(frame, ctx),
            Self::Stats(o) => o.draw(frame, ctx),
            Self::Models(o) => o.draw(frame, ctx),
            Self::Providers(o) => o.draw(frame, ctx),
            Self::Shortcuts(o) => o.draw(frame, ctx),
            Self::Git(o) => o.draw(frame, ctx),
            Self::Subagents(o) => o.draw(frame, ctx),
            Self::SubagentViewer(o) => o.draw(frame, ctx),
            Self::Jobs(o) => o.draw(frame, ctx),
            Self::Peers(o) => o.draw(frame, ctx),
        }
    }

    /// Native image placements for the frame just drawn. Only the git overlay previews images.
    fn native_placements(&self) -> Vec<crate::ui::images::Placement> {
        match self {
            Self::Git(o) => o.native_placements(),
            _ => Vec::new(),
        }
    }

    pub(super) fn handle(&mut self, event: &Event, keys: &Keymap) -> OverlayEvent {
        if let Self::Activity(activity) = self {
            return activity.handle(event, keys);
        }
        if let Event::Mouse(mouse) = event
            && !matches!(self, Self::Git(_) | Self::SubagentViewer(_))
        {
            return self.mouse(*mouse, keys);
        }
        match self {
            Self::Activity(o) => o.handle(event, keys),
            Self::Palette(o) => o.handle(event, keys),
            Self::Settings(o) => o.handle(event, keys),
            Self::ModelSettings(o) => o.event(event, keys),
            Self::BackupModels(o) => o.handle(event, keys),
            Self::HistorySearch(o) => o.handle(event, keys),
            Self::ImageSettings(o) => o.event(event, keys),
            Self::Compute(o) => o.handle(event, keys),
            Self::Improve(o) => o.handle(event, keys),
            Self::Extensions(o) => o.handle(event, keys),
            Self::Stats(o) => o.handle(event, keys),
            Self::Models(o) => o.handle(event, keys),
            Self::Providers(o) => o.handle(event, keys),
            Self::Shortcuts(o) => o.handle(event, keys),
            Self::Subagents(o) => o.handle(event, keys),
            Self::Git(o) => o.handle(event, keys),
            Self::SubagentViewer(o) => o.handle(event, keys, std::time::Instant::now()),
            Self::Jobs(o) => o.handle(event, keys),
            Self::Peers(o) => o.handle(event, keys),
        }
    }

    /// Mouse input for panels without their own mouse handling (git has one). A left click selects
    /// the row drawn there in the palette and jobs; the wheel moves the selection like the arrow
    /// keys. Jobs ignore the wheel while attached, because arrow keys then belong to the job.
    fn mouse(&mut self, mouse: crossterm::event::MouseEvent, keys: &Keymap) -> OverlayEvent {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEventKind};
        let arrow = match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                return match self {
                    Self::Palette(o) => o.click(mouse.column, mouse.row),
                    Self::Jobs(o) => o.click(mouse.row),
                    Self::Settings(o) => o.click(mouse.column, mouse.row),
                    Self::Models(o) => o.click(mouse.column, mouse.row),
                    Self::Providers(o) => o.click(mouse.column, mouse.row),
                    Self::Compute(o) => o.click(mouse.column, mouse.row),
                    Self::Stats(o) => o.click(mouse.column, mouse.row),
                    Self::Peers(o) => o.click(mouse.column, mouse.row),
                    Self::Subagents(o) => {
                        o.click(mouse.column, mouse.row, std::time::Instant::now())
                    }
                    _ => OverlayEvent::None,
                };
            }
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
                let down = matches!(mouse.kind, MouseEventKind::ScrollDown);
                if let Self::Subagents(o) = self
                    && o.wheel_over_inspector(mouse.column, mouse.row, down)
                {
                    return OverlayEvent::None;
                }
                if down { KeyCode::Down } else { KeyCode::Up }
            }
            _ => return OverlayEvent::None,
        };
        if matches!(self, Self::Jobs(o) if o.attached().is_some()) {
            return OverlayEvent::None;
        }
        self.handle(&Event::Key(KeyEvent::new(arrow, KeyModifiers::NONE)), keys)
    }

    pub(super) fn banner(&mut self, message: String, is_error: bool) {
        match self {
            Self::Activity(o) => o.panel.banner(message, is_error),
            Self::Models(o) => o.set_status(message, is_error),
            Self::Compute(o) => o.banner(message, is_error),
            Self::Improve(o) => o.banner(message, is_error),
            Self::Extensions(o) => o.banner(message, is_error),
            Self::Providers(o) => o.set_status(message, is_error),
            Self::ModelSettings(o) => o.banner(message, is_error),
            Self::BackupModels(o) => o.banner(message, is_error),
            Self::ImageSettings(o) => o.banner(message, is_error),
            Self::Subagents(o) => o.banner(message, is_error),
            Self::SubagentViewer(o) => o.set_notice(message),
            Self::Jobs(o) => o.banner(message, is_error),
            Self::Peers(o) => o.banner(message, is_error),
            Self::Settings(o) => o.banner(message, is_error),
            Self::Palette(_)
            | Self::Shortcuts(_)
            | Self::Git(_)
            | Self::Stats(_)
            | Self::HistorySearch(_) => {}
        }
    }
}

/// Starts `work` as the background job in `slot`. Progress lines it reports reach the transcript as
/// the main loop drains them. Returns false, leaving `slot` alone, when another job is still running.
pub(crate) fn start_streaming_job(
    slot: &mut Option<AuthJob>,
    label: &'static str,
    work: impl FnOnce(
        std::sync::Arc<std::sync::atomic::AtomicBool>,
        &mut dyn FnMut(&str),
    ) -> anyhow::Result<String>
    + Send
    + 'static,
) -> bool {
    if slot.is_some() {
        return false;
    }
    let (sender, receiver) = std::sync::mpsc::channel();
    let (line_sender, line_receiver) = std::sync::mpsc::channel::<String>();
    let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let worker_cancel = cancel.clone();
    std::thread::spawn(move || {
        let mut progress = |line: &str| {
            let _ = line_sender.send(line.to_owned());
        };
        let _ = sender.send(work(worker_cancel, &mut progress));
    });
    *slot = Some(AuthJob {
        label,
        receiver,
        cancel,
        lines: Some(line_receiver),
        model: None,
    });
    true
}
