use std::time::Duration;

use image::RgbaImage;

use super::{
    ax::{AxHandle, AxProps},
    control::OperationToken,
    error::{CoreResult, DesktopError},
    frame::FrameGeometry,
    keys::KeyName,
    menus::DesktopMenuItem,
    types::{
        CaptureCaps, DesktopCapabilities, DesktopDisplay, DesktopWindow, DisplaySelector, Target,
    },
};

/// How window-targeted input reaches its target.
///
/// `Background` avoids deliberate activation and physical pointer movement;
/// unsupported routes refuse, and detected focus side effects surface as
/// potentially delivered input. `Foreground` is the explicit `takeover: true`
/// escalation: it activates the target and restores state where the OS allows,
/// without overwriting a newer user focus choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DeliveryMode {
    #[default]
    Background,
    Foreground,
}

impl DeliveryMode {
    pub(crate) const fn from_takeover(takeover: Option<bool>) -> Self {
        if matches!(takeover, Some(true)) {
            Self::Foreground
        } else {
            Self::Background
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MouseButton {
    #[default]
    Left,
    Right,
    Middle,
}

impl MouseButton {
    pub(crate) fn parse(value: Option<&str>) -> CoreResult<Self> {
        match value.map(str::trim) {
            None => Ok(Self::Left),
            Some(value) if value.eq_ignore_ascii_case("left") => Ok(Self::Left),
            Some(value) if value.eq_ignore_ascii_case("right") => Ok(Self::Right),
            Some(value) if value.eq_ignore_ascii_case("middle") => Ok(Self::Middle),
            Some(value) => Err(DesktopError::input_failed(format!(
                "unknown button '{value}'"
            ))),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub meta: bool,
}

#[derive(Debug, Clone)]
pub enum PointerEvent {
    Click {
        x: f64,
        y: f64,
        button: MouseButton,
        count: u32,
        modifiers: Modifiers,
    },
    Move {
        x: f64,
        y: f64,
    },
    Drag {
        path: Vec<(f64, f64)>,
        button: MouseButton,
        modifiers: Modifiers,
        keys: Vec<KeyName>,
    },
    Hold {
        x: f64,
        y: f64,
        button: MouseButton,
        keys: Vec<KeyName>,
        duration: Duration,
    },
    Scroll {
        x: f64,
        y: f64,
        dx: f64,
        dy: f64,
    },
}

impl PointerEvent {
    /// Map screenshot points while preserving gesture options and scroll deltas.
    pub(super) fn map_points(
        self,
        mut map: impl FnMut(f64, f64) -> CoreResult<(f64, f64)>,
    ) -> CoreResult<Self> {
        Ok(match self {
            Self::Click {
                x,
                y,
                button,
                count,
                modifiers,
            } => {
                let (x, y) = map(x, y)?;
                Self::Click {
                    x,
                    y,
                    button,
                    count,
                    modifiers,
                }
            }
            Self::Move { x, y } => {
                let (x, y) = map(x, y)?;
                Self::Move { x, y }
            }
            Self::Drag {
                mut path,
                button,
                modifiers,
                keys,
            } => {
                for point in &mut path {
                    *point = map(point.0, point.1)?;
                }
                Self::Drag {
                    path,
                    button,
                    modifiers,
                    keys,
                }
            }
            Self::Hold {
                x,
                y,
                button,
                keys,
                duration,
            } => {
                let (x, y) = map(x, y)?;
                Self::Hold {
                    x,
                    y,
                    button,
                    keys,
                    duration,
                }
            }
            Self::Scroll { x, y, dx, dy } => {
                let (x, y) = map(x, y)?;
                Self::Scroll { x, y, dx, dy }
            }
        })
    }
}

#[cfg(test)]
mod tests;

pub trait Backend: Send {
    fn capabilities(&mut self) -> DesktopCapabilities;
    fn displays(&mut self) -> CoreResult<Vec<DesktopDisplay>>;
    fn windows(&mut self) -> CoreResult<Vec<DesktopWindow>>;
    fn window(&mut self, id: &str) -> CoreResult<DesktopWindow> {
        self.windows()?
            .into_iter()
            .find(|window| window.id == id)
            .ok_or_else(|| DesktopError::window_not_found(format!("window '{id}' was not found")))
    }
    fn window_snapshot(&mut self) -> CoreResult<super::types::DesktopWindowSnapshot> {
        Ok(super::types::DesktopWindowSnapshot {
            windows: self.windows()?,
            truncated: false,
            limit: None,
        })
    }
    /// Explicit display keyboard input must establish the focused surface's
    /// real global monitor, not infer it from window-relative coordinates.
    fn focused_keyboard_window(&mut self) -> CoreResult<DesktopWindow> {
        self.windows()?
            .into_iter()
            .find(|window| window.focused)
            .ok_or_else(|| {
                DesktopError::invalid_target(
                    "no focused window was found for display keyboard input",
                )
            })
    }
    fn validate_frame_layout(&mut self, frame: &FrameGeometry) -> CoreResult<()> {
        let displays = self.displays().map_err(|error| {
            DesktopError::invalid_coordinate_frame(format!(
                "cannot establish current display layout: {error}"
            ))
        })?;
        frame.validate_layout(&displays)
    }
    fn capture(
        &mut self,
        target: &Target,
        caps: &CaptureCaps,
        selector: Option<&DisplaySelector>,
    ) -> CoreResult<(RgbaImage, FrameGeometry)>;
    /// The desktop for screen replay, polled every `interval`. `None` means the backend knows
    /// nothing was drawn since the previous call; others capture each time.
    fn replay_pixels(
        &mut self,
        caps: &CaptureCaps,
        _interval: std::time::Duration,
    ) -> CoreResult<Option<RgbaImage>> {
        self.capture(&Target::Desktop, caps, None)
            .map(|(pixels, _)| Some(pixels))
    }
    fn pointer(
        &mut self,
        target: &Target,
        ev: PointerEvent,
        frame: &FrameGeometry,
        mode: DeliveryMode,
        token: &OperationToken,
    ) -> CoreResult<()>;
    fn type_text(
        &mut self,
        target: &Target,
        text: &str,
        mode: DeliveryMode,
        token: &OperationToken,
    ) -> CoreResult<()>;
    fn key_chord(
        &mut self,
        target: &Target,
        keys: &[KeyName],
        mode: DeliveryMode,
        token: &OperationToken,
    ) -> CoreResult<()>;
    fn hold_keys(
        &mut self,
        target: &Target,
        keys: &[KeyName],
        duration: Duration,
        mode: DeliveryMode,
        token: &OperationToken,
    ) -> CoreResult<()>;
    fn menu_items(
        &mut self,
        window: &DesktopWindow,
        path: &[String],
    ) -> CoreResult<Vec<DesktopMenuItem>>;
    fn menu_select(
        &mut self,
        window: &DesktopWindow,
        path: &[String],
        mode: DeliveryMode,
        token: &OperationToken,
    ) -> CoreResult<()>;
    fn bring_to_current_space(&mut self, _id: &str, _token: &OperationToken) -> CoreResult<()> {
        Err(DesktopError::new(
            super::error::ErrorCode::SpaceUnsupported,
            "moving windows between Spaces is available only on macOS",
        ))
    }
    fn raise_window(&mut self, id: &str, token: &OperationToken) -> CoreResult<()>;
    fn ax(&mut self) -> Option<&mut dyn AxBackend>;
}

pub trait AxBackend {
    fn window_root(&mut self, win: &DesktopWindow) -> CoreResult<AxHandle>;
    /// Resolves an element's owning top-level window for coordinate input.
    /// Refuses missing or ambiguous ownership instead of hit-testing unrelated
    /// windows.
    fn window_id(&mut self, h: &AxHandle, windows: &[DesktopWindow]) -> CoreResult<String>;
    fn props(&mut self, h: &AxHandle) -> CoreResult<AxProps>;
    fn children(&mut self, h: &AxHandle) -> CoreResult<Vec<AxHandle>>;
    /// Snapshot text does not expose the exact direct child count.
    fn snapshot_props(&mut self, h: &AxHandle) -> CoreResult<AxProps> {
        self.props(h)
    }
    /// Returns up to `limit` children and whether more exist, even for a zero limit.
    fn bounded_children(
        &mut self,
        h: &AxHandle,
        limit: usize,
    ) -> CoreResult<(Vec<AxHandle>, bool)> {
        let mut children = self.children(h)?;
        let more = children.len() > limit;
        children.truncate(limit);
        Ok((children, more))
    }
    fn parent(&mut self, h: &AxHandle) -> CoreResult<Option<AxHandle>>;
    fn perform(&mut self, h: &AxHandle, action: &str) -> CoreResult<()>;
    fn set_value(&mut self, h: &AxHandle, value: &str) -> CoreResult<()>;
    fn focus(&mut self, h: &AxHandle) -> CoreResult<()>;
    fn element_at(&mut self, x: f64, y: f64) -> CoreResult<Option<AxHandle>>;
    fn focused_element(&mut self) -> CoreResult<Option<AxHandle>>;
    fn attributes(&mut self, h: &AxHandle) -> CoreResult<Vec<(String, String)>>;
    /// Whether the element `h` was read from still exists. Backends whose
    /// identities a later element can take over once the first is gone check
    /// it, so a ref is never renewed onto the newcomer.
    #[cfg(any(dial_desktop_macos, dial_desktop_windows, dial_desktop_linux, test))]
    fn alive(&mut self, _h: &AxHandle) -> bool {
        true
    }
}
