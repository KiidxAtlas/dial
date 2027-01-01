#[cfg(target_os = "windows")]
mod ax;
#[cfg(target_os = "windows")]
mod capture;
pub mod delivery;
#[cfg(any(target_os = "windows", test))]
mod geometry;
#[cfg(target_os = "windows")]
mod input;
#[cfg(target_os = "windows")]
mod menus;
#[cfg(target_os = "windows")]
mod window;

#[cfg(target_os = "windows")]
use enigo::Enigo;
#[cfg(target_os = "windows")]
use image::RgbaImage;

#[cfg(target_os = "windows")]
use self::ax::Win32Ax;
#[cfg(target_os = "windows")]
use super::backend::{
    AxBackend, Backend, DeliveryMode, NativeBatchOutcome, NativeBatchStep, PointerEvent,
};
#[cfg(target_os = "windows")]
use super::control::OperationToken;
#[cfg(target_os = "windows")]
use super::error::CoreResult;
#[cfg(target_os = "windows")]
use super::frame::FrameGeometry;
#[cfg(target_os = "windows")]
use super::keys::KeyName;
#[cfg(target_os = "windows")]
use super::types::{
    CaptureCaps, DesktopCapabilities, DesktopDisplay, DesktopPoint, DesktopWindow, DisplaySelector,
    Target, WindowAction, WindowBounds,
};

#[cfg(target_os = "windows")]
pub(crate) struct Win32Backend {
    display: DisplaySelector,
    global_input: Enigo,
    ax: Win32Ax,
}

#[cfg(target_os = "windows")]
impl Win32Backend {
    pub(crate) fn new(display: DisplaySelector) -> CoreResult<Self> {
        // Initialize DPI awareness before xcap or input observes desktop
        // geometry, keeping both APIs in the same per-monitor physical
        // coordinate regime.
        let global_input = input::create_global_input()?;
        let _ = capture::displays()?;
        Ok(Self {
            display,
            global_input,
            ax: Win32Ax::new(),
        })
    }
}

#[cfg(target_os = "windows")]
impl Backend for Win32Backend {
    fn capabilities(&mut self) -> DesktopCapabilities {
        let display_count =
            capture::displays().map_or(0, |displays| displays.len().min(u32::MAX as usize) as u32);
        DesktopCapabilities {
            backend: "win32".to_string(),
            display_server: Some("win32".to_string()),
            capture: display_count > 0,
            input: true,
            ax: true,
            background_window_input: true,
            takeover: true,
            applications: super::applications::supported(),
            menus: true,
            held_input: true,
            spaces: false,
            global_escape: true,
            capture_permission: if display_count > 0 {
                "granted"
            } else {
                "unknown"
            }
            .to_string(),
            input_permission: "granted".to_string(),
            ax_permission: "granted".to_string(),
            display_count,
        }
    }

    fn displays(&mut self) -> CoreResult<Vec<DesktopDisplay>> {
        capture::displays()
    }

    fn windows(&mut self) -> CoreResult<Vec<DesktopWindow>> {
        capture::windows()
    }

    fn capture(
        &mut self,
        target: &Target,
        _caps: &CaptureCaps,
        selector: Option<&DisplaySelector>,
    ) -> CoreResult<(RgbaImage, FrameGeometry)> {
        let explicit = target.display_selector();
        capture::capture(
            selector.or(explicit.as_ref()).unwrap_or(&self.display),
            target,
        )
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
        input::pointer(&mut self.global_input, &mut self.ax, target, event, mode)
    }

    fn type_text(
        &mut self,
        target: &Target,
        text: &str,
        mode: DeliveryMode,
        token: &OperationToken,
    ) -> CoreResult<()> {
        token.check()?;
        input::type_text(target, text, mode)
    }

    fn key_chord(
        &mut self,
        target: &Target,
        keys: &[KeyName],
        mode: DeliveryMode,
        token: &OperationToken,
    ) -> CoreResult<()> {
        token.check()?;
        input::key_chord(&mut self.global_input, target, keys, mode)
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
        input::hold_keys(&mut self.global_input, target, keys, duration, mode)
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
            return input::foreground_batch(id, steps, stop_on_dialog);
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
                        super::error::DesktopError::invalid_coordinate_frame(
                            "batch pointer step requires a captured coordinate frame",
                        )
                    })?;
                    self.pointer(target, event.clone(), frame, mode, token)?;
                }
                NativeBatchStep::TypeText(text) => self.type_text(target, text, mode, token)?,
                NativeBatchStep::KeyChord(keys) => self.key_chord(target, keys, mode, token)?,
                NativeBatchStep::Wait(duration) => super::control::wait(*duration)?,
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
        menus::items(window, path)
    }

    fn menu_select(
        &mut self,
        window: &DesktopWindow,
        path: &[String],
        _mode: DeliveryMode,
        token: &OperationToken,
    ) -> CoreResult<()> {
        token.check()?;
        menus::select(window, path)
    }

    fn raise_window(&mut self, id: &str, token: &OperationToken) -> CoreResult<()> {
        token.check()?;
        input::raise_window(id)
    }

    fn set_window_bounds(
        &mut self,
        id: &str,
        bounds: &WindowBounds,
        token: &OperationToken,
    ) -> CoreResult<DesktopWindow> {
        token.check()?;
        let current = self.window(id)?;
        input::set_window_bounds(id, &current, bounds)?;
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
        input::window_action(id, action)
    }

    fn cursor_position(&mut self) -> CoreResult<DesktopPoint> {
        input::cursor_position()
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
        input::key_state(&mut self.global_input, target, key, down, mode)
    }

    fn ax(&mut self) -> Option<&mut dyn AxBackend> {
        Some(&mut self.ax)
    }
}
