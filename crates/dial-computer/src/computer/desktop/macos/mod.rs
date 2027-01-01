mod ax;
mod capture;
pub(crate) use capture::{
    capture_permission, classify_sound, mark_replay_worker, ocr_png, spawn_audio,
};
mod date;
mod input;
mod native_helper;
mod process;
mod skylight;
mod spaces;

pub(super) use ax::menus;
pub(crate) use ax::replay_control_title;
use image::RgbaImage;
use objc2_app_kit::{NSApplicationActivationOptions, NSRunningApplication};

use self::{ax::MacAx, capture::MacCapture, input::MacInput};
use super::{
    backend::{
        AxBackend, Backend, DeliveryMode, NativeBatchOutcome, NativeBatchStep, PointerEvent,
    },
    control::OperationToken,
    error::{CoreResult, DesktopError},
    frame::FrameGeometry,
    keys::KeyName,
    types::{
        CaptureCaps, DesktopCapabilities, DesktopDisplay, DesktopPoint, DesktopWindow,
        DisplaySelector, Target, WindowAction, WindowBounds,
    },
};

pub struct MacosBackend {
    capture: MacCapture,
    input: MacInput,
    ax: MacAx,
}

impl MacosBackend {
    pub(crate) fn new(display: DisplaySelector) -> CoreResult<Self> {
        Ok(Self {
            capture: MacCapture::new(display),
            input: MacInput::new()?,
            ax: MacAx::new(),
        })
    }

    fn require_input_permission() -> CoreResult<()> {
        ax::require_trusted("macOS Accessibility permission is required for native input")
    }
}

impl Backend for MacosBackend {
    fn capabilities(&mut self) -> DesktopCapabilities {
        let capture_permission = capture::capture_permission();
        let input_permission = ax::is_trusted();
        let display_count = if capture_permission {
            self.capture.displays().map_or(0, |displays| {
                u32::try_from(displays.len()).unwrap_or(u32::MAX)
            })
        } else {
            0
        };
        DesktopCapabilities {
            backend: "quartz".to_string(),
            display_server: Some("Quartz WindowServer".to_string()),
            capture: capture::capture_available() && capture_permission && display_count > 0,
            input: input_permission,
            ax: input_permission,
            background_window_input: input_permission && skylight::is_available(),
            takeover: skylight::takeover_available(),
            applications: super::applications::supported(),
            menus: input_permission,
            held_input: input_permission,
            spaces: spaces::supported(),
            global_escape: true,
            capture_permission: permission_label(capture_permission),
            input_permission: permission_label(input_permission),
            ax_permission: permission_label(input_permission),
            display_count,
        }
    }

    fn displays(&mut self) -> CoreResult<Vec<DesktopDisplay>> {
        self.capture.displays()
    }

    fn windows(&mut self) -> CoreResult<Vec<DesktopWindow>> {
        self.capture.windows()
    }

    fn window(&mut self, id: &str) -> CoreResult<DesktopWindow> {
        self.capture.window(id)
    }

    fn window_snapshot(&mut self) -> CoreResult<super::types::DesktopWindowSnapshot> {
        self.capture.window_snapshot()
    }

    fn capture(
        &mut self,
        target: &Target,
        _caps: &CaptureCaps,
        selector: Option<&DisplaySelector>,
    ) -> CoreResult<(RgbaImage, FrameGeometry)> {
        self.capture.capture(target, selector)
    }

    fn replay_pixels(
        &mut self,
        _caps: &CaptureCaps,
        interval: std::time::Duration,
    ) -> CoreResult<Option<RgbaImage>> {
        self.capture.replay(interval)
    }

    fn pointer(
        &mut self,
        target: &Target,
        event: PointerEvent,
        _frame: &FrameGeometry,
        mode: DeliveryMode,
        token: &OperationToken,
    ) -> CoreResult<()> {
        token.check()?;
        Self::require_input_permission()?;
        self.input.pointer(target, event, mode, &self.capture)
    }

    fn type_text(
        &mut self,
        target: &Target,
        text: &str,
        mode: DeliveryMode,
        token: &OperationToken,
    ) -> CoreResult<()> {
        token.check()?;
        Self::require_input_permission()?;
        self.input.type_text(target, text, mode, &self.capture)
    }

    fn key_chord(
        &mut self,
        target: &Target,
        keys: &[KeyName],
        mode: DeliveryMode,
        token: &OperationToken,
    ) -> CoreResult<()> {
        token.check()?;
        Self::require_input_permission()?;
        self.input.key_chord(target, keys, mode, &self.capture)
    }

    fn hold_keys(
        &mut self,
        target: &Target,
        keys: &[KeyName],
        duration: std::time::Duration,
        mode: DeliveryMode,
        token: &OperationToken,
    ) -> CoreResult<()> {
        token.check()?;
        Self::require_input_permission()?;
        self.input
            .hold_keys(target, keys, duration, mode, &self.capture)
    }

    fn batch(
        &mut self,
        target: &Target,
        steps: &[NativeBatchStep],
        frame: Option<&FrameGeometry>,
        mode: DeliveryMode,
        stop_on_dialog: bool,
        token: &OperationToken,
    ) -> CoreResult<NativeBatchOutcome> {
        token.check()?;
        Self::require_input_permission()?;
        if let Target::Window(id) = target
            && mode == DeliveryMode::Foreground
        {
            return self
                .input
                .foreground_batch(id, steps, stop_on_dialog, &self.capture);
        }
        let dialog_watch = if stop_on_dialog {
            if let Target::Window(id) = target {
                let win = self.window(id)?;
                win.pid.map(|pid| {
                    let prior: std::collections::HashSet<String> = self
                        .windows()
                        .unwrap_or_default()
                        .into_iter()
                        .filter(|w| w.pid == Some(pid) && w.id != *id)
                        .map(|w| w.id)
                        .collect();
                    (id.clone(), pid, prior)
                })
            } else {
                None
            }
        } else {
            None
        };
        let mut completed = 0usize;
        for step in steps {
            token.check()?;
            match step {
                NativeBatchStep::Pointer(event) => {
                    let frame = frame.ok_or_else(|| {
                        DesktopError::invalid_coordinate_frame(
                            "batch pointer step requires a captured coordinate frame",
                        )
                    })?;
                    self.pointer(target, event.clone(), frame, mode, token)?;
                }
                NativeBatchStep::TypeText(text) => {
                    self.type_text(target, text, mode, token)?;
                }
                NativeBatchStep::KeyChord(keys) => {
                    self.key_chord(target, keys, mode, token)?;
                }
                NativeBatchStep::Wait(duration) => {
                    super::control::wait(*duration)?;
                }
            }
            completed += 1;
            if !step.is_wait()
                && let Some((target_id, pid, prior)) = &dialog_watch
                && let Ok(windows) = self.windows()
            {
                let opened = super::backend::newly_opened_dialogs(windows, target_id, *pid, prior);
                if !opened.is_empty() {
                    return Ok(NativeBatchOutcome {
                        completed,
                        dialogs: opened,
                    });
                }
            }
        }
        Ok(NativeBatchOutcome {
            completed,
            dialogs: Vec::new(),
        })
    }

    fn menu_items(
        &mut self,
        window: &DesktopWindow,
        path: &[String],
    ) -> CoreResult<Vec<super::menus::DesktopMenuItem>> {
        Self::require_input_permission()?;
        menus::items(window, path)
    }

    fn menu_select(
        &mut self,
        window: &DesktopWindow,
        path: &[String],
        mode: DeliveryMode,
        token: &OperationToken,
    ) -> CoreResult<()> {
        token.check()?;
        Self::require_input_permission()?;
        menus::select(window, path, mode)
    }

    fn bring_to_current_space(&mut self, id: &str, token: &OperationToken) -> CoreResult<()> {
        token.check()?;
        spaces::bring_to_current_space(id)
    }

    fn raise_window(&mut self, id: &str, token: &OperationToken) -> CoreResult<()> {
        token.check()?;
        Self::require_input_permission()?;
        let window = self.capture.window(id)?;
        self.ax.raise(&window)?;
        token.check()?;
        let pid = window.pid.ok_or_else(|| {
            DesktopError::input_failed(format!("window {id} has no owning process id"))
        })?;
        let pid = i32::try_from(pid).map_err(|_| {
            DesktopError::input_failed(format!("window {id} has an invalid process id"))
        })?;
        let app = NSRunningApplication::runningApplicationWithProcessIdentifier(pid).ok_or_else(
            || {
                DesktopError::window_not_found(format!(
                    "application for window '{id}' is no longer running"
                ))
            },
        )?;
        token.check()?;
        if !app.activateWithOptions(NSApplicationActivationOptions::empty()) {
            return Err(DesktopError::input_failed(format!(
                "activation request for window '{id}' was rejected"
            )));
        }
        Ok(())
    }

    fn set_window_bounds(
        &mut self,
        id: &str,
        bounds: &WindowBounds,
        token: &OperationToken,
    ) -> CoreResult<DesktopWindow> {
        token.check()?;
        Self::require_input_permission()?;
        let window = self.capture.window(id)?;
        self.ax.set_bounds(&window, bounds)?;
        token.check()?;
        self.capture.window(id)
    }

    fn window_action(
        &mut self,
        id: &str,
        action: WindowAction,
        token: &OperationToken,
    ) -> CoreResult<()> {
        token.check()?;
        Self::require_input_permission()?;
        let window = self.capture.window(id)?;
        self.ax.window_action(&window, action)
    }

    fn cursor_position(&mut self) -> CoreResult<DesktopPoint> {
        MacInput::cursor_position()
    }

    fn key_state(
        &mut self,
        target: &Target,
        key: KeyName,
        down: bool,
        mode: DeliveryMode,
        token: &OperationToken,
    ) -> CoreResult<()> {
        token.check()?;
        Self::require_input_permission()?;
        self.input.key_state(target, key, down, mode, &self.capture)
    }

    fn ax(&mut self) -> Option<&mut dyn AxBackend> {
        Some(&mut self.ax)
    }
}

fn permission_label(granted: bool) -> String {
    if granted {
        "granted".to_string()
    } else {
        "denied".to_string()
    }
}
