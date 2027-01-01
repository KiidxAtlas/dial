mod capture;
mod input;
mod keymap;
mod mpx;
mod toolkit;
mod uinput;
mod wm;

use capture::X11Capture;
use image::RgbaImage;
use input::X11Input;

use super::ax::AtSpiAx;
use crate::computer::desktop::{
    backend::{
        AxBackend, Backend, DeliveryMode, NativeBatchOutcome, NativeBatchStep, PointerEvent,
    },
    control::OperationToken,
    error::{CoreResult, DesktopError},
    frame::FrameGeometry,
    keys::KeyName,
    menus::DesktopMenuItem,
    types::{
        CaptureCaps, DesktopCapabilities, DesktopDisplay, DesktopPoint, DesktopWindow,
        DisplaySelector, Target, WindowAction, WindowBounds,
    },
};

pub struct X11Backend {
    capture: X11Capture,
    input: X11Input,
    ax: Option<AtSpiAx>,
    display_server: Option<String>,
}

impl X11Backend {
    pub(crate) fn new(display: DisplaySelector) -> CoreResult<Self> {
        let capture = X11Capture::new(display)?;
        let input = X11Input::new(capture.connection(), capture.root())?;
        let ax = AtSpiAx::new().ok();
        Ok(Self {
            capture,
            input,
            ax,
            display_server: std::env::var("DISPLAY").ok(),
        })
    }
}

impl Backend for X11Backend {
    fn capabilities(&mut self) -> DesktopCapabilities {
        let displays = self.capture.displays();
        DesktopCapabilities {
            backend: "x11".to_string(),
            display_server: self.display_server.clone(),
            capture: displays.is_ok(),
            input: true,
            ax: self.ax.is_some(),
            background_window_input: true,
            takeover: true,
            applications: crate::computer::desktop::applications::supported(),
            menus: self.ax.is_some(),
            held_input: true,
            spaces: false,
            global_escape: !crate::computer::linux_display::DisplayServer::in_wayland_session(),
            capture_permission: if displays.is_ok() {
                "granted"
            } else {
                "unavailable"
            }
            .to_string(),
            input_permission: "granted".to_string(),
            ax_permission: if self.ax.is_some() {
                "granted"
            } else {
                "unavailable"
            }
            .to_string(),
            display_count: displays
                .map_or(0, |items| u32::try_from(items.len()).unwrap_or(u32::MAX)),
        }
    }

    fn displays(&mut self) -> CoreResult<Vec<DesktopDisplay>> {
        self.capture.displays()
    }

    fn windows(&mut self) -> CoreResult<Vec<DesktopWindow>> {
        self.capture.windows()
    }

    fn capture(
        &mut self,
        target: &Target,
        _caps: &CaptureCaps,
        selector: Option<&DisplaySelector>,
    ) -> CoreResult<(RgbaImage, FrameGeometry)> {
        self.capture.capture(target, selector)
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
        self.input.pointer(target, event, mode)
    }

    fn type_text(
        &mut self,
        target: &Target,
        text: &str,
        mode: DeliveryMode,
        token: &OperationToken,
    ) -> CoreResult<()> {
        token.check()?;
        self.input.type_text(target, text, mode)
    }

    fn key_chord(
        &mut self,
        target: &Target,
        keys: &[KeyName],
        mode: DeliveryMode,
        token: &OperationToken,
    ) -> CoreResult<()> {
        token.check()?;
        self.input.key_chord(target, keys, mode)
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
        self.input.hold_keys(target, keys, duration, mode)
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
        if let Target::Window(id) = target
            && mode == DeliveryMode::Foreground
        {
            let capture = &self.capture;
            return self
                .input
                .foreground_batch(id, steps, stop_on_dialog, || capture.windows());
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
                NativeBatchStep::TypeText(text) => self.type_text(target, text, mode, token)?,
                NativeBatchStep::KeyChord(keys) => self.key_chord(target, keys, mode, token)?,
                NativeBatchStep::Wait(duration) => {
                    crate::computer::desktop::control::wait(*duration)?
                }
            }
            completed += 1;
            if !step.is_wait()
                && let Some((target_id, pid, prior)) = &dialog_watch
                && let Ok(windows) = self.windows()
            {
                let opened = crate::computer::desktop::backend::newly_opened_dialogs(
                    windows, target_id, *pid, prior,
                );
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
    ) -> CoreResult<Vec<DesktopMenuItem>> {
        super::menus::items(window, path)
    }

    fn menu_select(
        &mut self,
        window: &DesktopWindow,
        path: &[String],
        _mode: DeliveryMode,
        token: &OperationToken,
    ) -> CoreResult<()> {
        token.check()?;
        super::menus::select(window, path)
    }

    fn raise_window(&mut self, id: &str, token: &OperationToken) -> CoreResult<()> {
        token.check()?;
        let window = id
            .parse::<u32>()
            .map_err(|_| DesktopError::window_not_found(format!("invalid X11 window id {id}")))?;
        self.input.raise_window(window)
    }

    fn set_window_bounds(
        &mut self,
        id: &str,
        bounds: &WindowBounds,
        token: &OperationToken,
    ) -> CoreResult<DesktopWindow> {
        token.check()?;
        let window = id
            .parse::<u32>()
            .map_err(|_| DesktopError::window_not_found(format!("invalid X11 window id {id}")))?;
        self.input.set_window_bounds(window, bounds)?;
        token.check()?;
        self.window(id)
    }

    fn window_action(
        &mut self,
        id: &str,
        action: WindowAction,
        token: &OperationToken,
    ) -> CoreResult<()> {
        token.check()?;
        let window = id
            .parse::<u32>()
            .map_err(|_| DesktopError::window_not_found(format!("invalid X11 window id {id}")))?;
        self.input.window_action(window, action)
    }

    fn cursor_position(&mut self) -> CoreResult<DesktopPoint> {
        self.input.cursor_position()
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
        self.input.key_state(target, key, down, mode)
    }

    fn ax(&mut self) -> Option<&mut dyn AxBackend> {
        self.ax.as_mut().map(|ax| ax as &mut dyn AxBackend)
    }
}
