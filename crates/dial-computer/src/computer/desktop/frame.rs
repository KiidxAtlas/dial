use std::io::Cursor;

#[cfg(any(test, dial_desktop_macos, dial_desktop_windows, dial_desktop_linux))]
use image::Rgba;
use image::{DynamicImage, ImageFormat, RgbaImage, imageops::FilterType};

use super::{
    error::{CoreResult, DesktopError},
    types::{CaptureCaps, CaptureRegion, DesktopDisplay, DesktopWindow, DisplaySelector},
};

pub const MAX_COMPOSITE_PIXELS: u64 = 268_435_456;

#[derive(Debug, Clone, PartialEq)]
struct FrameRegion {
    id: String,
    scale: f64,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    pixel_x: f64,
    pixel_y: f64,
    pixel_width: f64,
    pixel_height: f64,
}

#[derive(Debug, Clone, PartialEq)]
struct DisplayGeometry {
    id: String,
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    scale: f64,
    pixel_width: u32,
    pixel_height: u32,
}

impl DisplayGeometry {
    fn matches(&self, display: &DesktopDisplay) -> bool {
        self.id == display.id
            && self.x == display.x
            && self.y == display.y
            && self.width == display.width
            && self.height == display.height
            && self.scale == display.scale
            && self.pixel_width == display.pixel_width
            && self.pixel_height == display.pixel_height
    }
}

#[derive(Debug, Clone, PartialEq)]
enum FrameKind {
    Desktop,
    #[cfg(any(test, dial_desktop_macos, dial_desktop_windows, dial_desktop_linux))]
    Window {
        captured_width: u32,
        captured_height: u32,
    },
    Identity,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FrameGeometry {
    width: u32,
    height: u32,
    regions: Vec<FrameRegion>,
    layout: Vec<DisplayGeometry>,
    kind: FrameKind,
}

impl FrameGeometry {
    #[cfg(any(test, dial_desktop_macos, dial_desktop_windows, dial_desktop_linux))]
    pub(crate) fn for_displays(displays: &[DesktopDisplay]) -> Self {
        let width = displays
            .iter()
            .map(|d| d.pixel_x.saturating_add(d.pixel_width))
            .max()
            .unwrap_or(0);
        let height = displays
            .iter()
            .map(|d| d.pixel_y.saturating_add(d.pixel_height))
            .max()
            .unwrap_or(0);
        let regions = displays
            .iter()
            .map(|d| FrameRegion {
                id: d.id.clone(),
                scale: d.scale,
                x: f64::from(d.x),
                y: f64::from(d.y),
                width: f64::from(d.width),
                height: f64::from(d.height),
                pixel_x: f64::from(d.pixel_x),
                pixel_y: f64::from(d.pixel_y),
                pixel_width: f64::from(d.pixel_width),
                pixel_height: f64::from(d.pixel_height),
            })
            .collect();
        Self {
            width,
            height,
            regions,
            layout: Vec::new(),
            kind: FrameKind::Desktop,
        }
    }

    /// A portal screenshot has image dimensions but no mapping to monitor coordinates.
    #[cfg(all(dial_desktop_linux, not(feature = "wayland-pipewire")))]
    pub(crate) fn unmapped_desktop(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            regions: Vec::new(),
            layout: Vec::new(),
            kind: FrameKind::Desktop,
        }
    }

    #[cfg(any(test, dial_desktop_macos, dial_desktop_windows, dial_desktop_linux))]
    pub(crate) fn for_window(window: &DesktopWindow, px_width: u32, px_height: u32) -> Self {
        Self {
            width: px_width,
            height: px_height,
            regions: vec![FrameRegion {
                id: window.id.clone(),
                scale: f64::from(px_width) / f64::from(window.width.max(1)),
                x: f64::from(window.x),
                y: f64::from(window.y),
                width: f64::from(window.width),
                height: f64::from(window.height),
                pixel_x: 0.0,
                pixel_y: 0.0,
                pixel_width: f64::from(px_width),
                pixel_height: f64::from(px_height),
            }],
            layout: Vec::new(),
            kind: FrameKind::Window {
                captured_width: window.width,
                captured_height: window.height,
            },
        }
    }

    pub(crate) const fn identity_global() -> Self {
        Self {
            width: u32::MAX,
            height: u32::MAX,
            regions: Vec::new(),
            layout: Vec::new(),
            kind: FrameKind::Identity,
        }
    }

    pub(crate) const fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    pub(crate) fn record_layout(&mut self, displays: &[DesktopDisplay]) -> CoreResult<()> {
        if self.kind == FrameKind::Desktop
            && self.regions.iter().any(|region| {
                !displays.iter().any(|display| {
                    region.id == display.id
                        && region.x == f64::from(display.x)
                        && region.y == f64::from(display.y)
                        && region.width == f64::from(display.width)
                        && region.height == f64::from(display.height)
                        && region.scale == display.scale
                })
            })
        {
            return Err(DesktopError::invalid_coordinate_frame(
                "desktop layout changed while capturing; capture this target again",
            ));
        }
        self.layout = displays
            .iter()
            .map(|display| DisplayGeometry {
                id: display.id.clone(),
                x: display.x,
                y: display.y,
                width: display.width,
                height: display.height,
                scale: display.scale,
                pixel_width: display.pixel_width,
                pixel_height: display.pixel_height,
            })
            .collect();
        Ok(())
    }

    pub(crate) fn validate_layout(&self, displays: &[DesktopDisplay]) -> CoreResult<()> {
        if self.layout.len() != displays.len()
            || self
                .layout
                .iter()
                .any(|recorded| !displays.iter().any(|display| recorded.matches(display)))
        {
            return Err(DesktopError::invalid_coordinate_frame(
                "desktop display layout changed since capture; capture this target again before \
				 coordinate input or zoom",
            ));
        }
        Ok(())
    }

    pub(crate) fn validate_window(&self, _window: Option<&DesktopWindow>) -> CoreResult<()> {
        #[cfg(any(test, dial_desktop_macos, dial_desktop_windows, dial_desktop_linux))]
        if let FrameKind::Window {
            captured_width,
            captured_height,
        } = self.kind
        {
            let current = _window.ok_or_else(|| {
                DesktopError::window_not_found("target window is no longer available")
            })?;
            if current.width != captured_width || current.height != captured_height {
                return Err(DesktopError::invalid_coordinate_frame(
                    "target window was resized since capture; capture it again before coordinate input \
					 or zoom",
                ));
            }
        }
        Ok(())
    }

    pub(crate) fn contains_display(&self, id: &str) -> bool {
        self.kind == FrameKind::Desktop && self.regions.iter().any(|region| region.id == id)
    }

    pub(crate) fn capture_selector(&self) -> Option<DisplaySelector> {
        if self.kind != FrameKind::Desktop {
            return None;
        }
        Some(match self.regions.as_slice() {
            [region] => DisplaySelector::Id(region.id.clone()),
            _ => DisplaySelector::All,
        })
    }

    pub(crate) fn validate_region(&self, region: &CaptureRegion) -> CoreResult<()> {
        let right = region.x + region.width;
        let bottom = region.y + region.height;
        if !region.x.is_finite()
            || !region.y.is_finite()
            || !region.width.is_finite()
            || !region.height.is_finite()
            || !right.is_finite()
            || !bottom.is_finite()
            || region.x < 0.0
            || region.y < 0.0
            || region.width <= 0.0
            || region.height <= 0.0
            || right <= region.x
            || bottom <= region.y
            || right > f64::from(self.width)
            || bottom > f64::from(self.height)
        {
            return Err(DesktopError::invalid_coordinate_frame(format!(
                "zoom region must be a finite, positive rectangle inside the last full capture ({}x{} \
				 px)",
                self.width, self.height
            )));
        }
        Ok(())
    }

    pub(crate) fn crop_region(
        &self,
        image: RgbaImage,
        fresh: &Self,
        region: &CaptureRegion,
        caps: &CaptureCaps,
    ) -> CoreResult<(RgbaImage, u32, u32)> {
        self.validate_region(region)?;
        let ratio_x = f64::from(fresh.width) / f64::from(self.width);
        let ratio_y = f64::from(fresh.height) / f64::from(self.height);
        let compatible = self.kind == fresh.kind
            && self.regions.len() == fresh.regions.len()
            && self
                .regions
                .iter()
                .zip(&fresh.regions)
                .all(|(base, current)| {
                    base.id == current.id
                        && base.width == current.width
                        && base.height == current.height
                        && (self.kind != FrameKind::Desktop
                            || (base.x == current.x
                                && base.y == current.y
                                && base.scale == current.scale))
                        && base.pixel_x.mul_add(ratio_x, -current.pixel_x).abs() < 0.5
                        && base.pixel_y.mul_add(ratio_y, -current.pixel_y).abs() < 0.5
                        && base
                            .pixel_width
                            .mul_add(ratio_x, -current.pixel_width)
                            .abs()
                            < 0.5
                        && base
                            .pixel_height
                            .mul_add(ratio_y, -current.pixel_height)
                            .abs()
                            < 0.5
                });
        if !compatible
            || image.dimensions() != fresh.dimensions()
            || image.width() == 0
            || image.height() == 0
        {
            return Err(DesktopError::invalid_coordinate_frame(
                "capture geometry changed since the full screenshot; capture this target again before \
				 zoom",
            ));
        }
        let left = (region.x * ratio_x).floor() as u32;
        let top = (region.y * ratio_y).floor() as u32;
        let right = ((region.x + region.width) * ratio_x)
            .ceil()
            .min(f64::from(image.width())) as u32;
        let bottom = ((region.y + region.height) * ratio_y)
            .ceil()
            .min(f64::from(image.height())) as u32;
        if right <= left || bottom <= top {
            return Err(DesktopError::invalid_coordinate_frame(
                "zoom region contains no native pixels",
            ));
        }
        let source_width = right - left;
        let source_height = bottom - top;
        if left == 0 && top == 0 && right == image.width() && bottom == image.height() {
            return Ok((apply_image_caps(image, caps)?, source_width, source_height));
        }
        let (width, height) = capped_dimensions(source_width, source_height, caps)?;
        let view = image::imageops::crop_imm(&image, left, top, source_width, source_height);
        let image = if (width, height) == (source_width, source_height) {
            view.to_image()
        } else {
            // Resize the view directly; never allocate an intermediate native-size
            // crop.
            image::imageops::resize(&*view, width, height, FilterType::Triangle)
        };
        Ok((image, source_width, source_height))
    }

    pub(crate) fn map_point(
        &self,
        x: f64,
        y: f64,
        current_window: Option<&DesktopWindow>,
    ) -> CoreResult<(f64, f64)> {
        if !x.is_finite()
            || !y.is_finite()
            || x < 0.0
            || y < 0.0
            || x >= f64::from(self.width)
            || y >= f64::from(self.height)
        {
            return Err(DesktopError::invalid_coordinate_frame(format!(
                "coordinate ({x}, {y}) is outside the last capture frame ({}x{} px); pointer/hit-test \
				 coordinates are pixels in the most recent screenshot of this target",
                self.width, self.height
            )));
        }
        if self.kind == FrameKind::Identity {
            return Ok((x, y));
        }
        self.validate_window(current_window)?;
        let region = self
			.regions
			.iter()
			.find(|r| {
				x >= r.pixel_x
					&& x < r.pixel_x + r.pixel_width
					&& y >= r.pixel_y
					&& y < r.pixel_y + r.pixel_height
			})
			.ok_or_else(|| {
				DesktopError::invalid_coordinate_frame(format!(
					"capture coordinate ({x}, {y}) falls between display regions; pick a point inside \
					 one display"
				))
			})?;
        let local_x = (x - region.pixel_x) * region.width / region.pixel_width;
        let local_y = (y - region.pixel_y) * region.height / region.pixel_height;
        match self.kind {
            #[cfg(any(test, dial_desktop_macos, dial_desktop_windows, dial_desktop_linux))]
            FrameKind::Window { .. } => {
                let current = current_window.ok_or_else(|| {
                    DesktopError::window_not_found("target window is no longer available")
                })?;
                Ok((
                    f64::from(current.x) + local_x,
                    f64::from(current.y) + local_y,
                ))
            }
            FrameKind::Desktop => Ok((region.x + local_x, region.y + local_y)),
            FrameKind::Identity => Ok((x, y)),
        }
    }

    fn scaled(&mut self, ratio_x: f64, ratio_y: f64, width: u32, height: u32) {
        for region in &mut self.regions {
            region.pixel_x *= ratio_x;
            region.pixel_width *= ratio_x;
            region.pixel_y *= ratio_y;
            region.pixel_height *= ratio_y;
        }
        self.width = width;
        self.height = height;
    }

    /// Maps a logical desktop/window rectangle (such as an AX element's bounds)
    /// into clamped pixel coordinates `(x, y, width, height)` in this frame.
    pub(crate) fn map_rect_to_pixels(
        &self,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    ) -> Option<(u32, u32, u32, u32)> {
        if !x.is_finite()
            || !y.is_finite()
            || !width.is_finite()
            || !height.is_finite()
            || width <= 0.0
            || height <= 0.0
            || self.width == 0
            || self.height == 0
        {
            return None;
        }
        if self.kind == FrameKind::Identity {
            let left = x.max(0.0).floor() as u32;
            let top = y.max(0.0).floor() as u32;
            let right = (x + width).max(0.0).ceil() as u32;
            let bottom = (y + height).max(0.0).ceil() as u32;
            return (right > left && bottom > top).then_some((
                left,
                top,
                right - left,
                bottom - top,
            ));
        }
        let x2 = x + width;
        let y2 = y + height;
        let region = self.regions.iter().find(|r| {
            r.width > 0.0
                && r.height > 0.0
                && x < r.x + r.width
                && x2 > r.x
                && y < r.y + r.height
                && y2 > r.y
        })?;
        let left_l = x.max(region.x);
        let top_l = y.max(region.y);
        let right_l = x2.min(region.x + region.width);
        let bottom_l = y2.min(region.y + region.height);
        if right_l <= left_l || bottom_l <= top_l {
            return None;
        }
        let scale_x = region.pixel_width / region.width;
        let scale_y = region.pixel_height / region.height;
        let left = (region.pixel_x + (left_l - region.x) * scale_x)
            .floor()
            .clamp(0.0, f64::from(self.width)) as u32;
        let top = (region.pixel_y + (top_l - region.y) * scale_y)
            .floor()
            .clamp(0.0, f64::from(self.height)) as u32;
        let right = (region.pixel_x + (right_l - region.x) * scale_x)
            .ceil()
            .clamp(0.0, f64::from(self.width)) as u32;
        let bottom = (region.pixel_y + (bottom_l - region.y) * scale_y)
            .ceil()
            .clamp(0.0, f64::from(self.height)) as u32;
        (right > left && bottom > top).then_some((left, top, right - left, bottom - top))
    }

    pub(crate) fn display_metadata(&self, source: &[DesktopDisplay]) -> Vec<DesktopDisplay> {
        self.regions
            .iter()
            .filter_map(|region| {
                source
                    .iter()
                    .find(|display| display.id == region.id)
                    .map(|display| (display, region))
            })
            .map(|(display, region)| DesktopDisplay {
                id: display.id.clone(),
                name: display.name.clone(),
                x: display.x,
                y: display.y,
                width: display.width,
                height: display.height,
                scale: display.scale,
                pixel_x: region.pixel_x.round() as u32,
                pixel_y: region.pixel_y.round() as u32,
                pixel_width: region.pixel_width.round().max(1.0) as u32,
                pixel_height: region.pixel_height.round().max(1.0) as u32,
                is_primary: display.is_primary,
            })
            .collect()
    }
}

/// Places each `(image, pixel_x, pixel_y)` tile onto a `width`×`height`
/// canvas filled with `background`, clipping tiles at the canvas edge.
///
/// A lone tile that already covers the canvas is the composite itself, so the
/// common single-display capture skips a second full-frame allocation and copy.
/// Tiles are pulled one at a time so multi-display captures hold at most one
/// display image beside the canvas.
#[cfg(any(test, dial_desktop_macos, dial_desktop_windows, dial_desktop_linux))]
pub fn compose<I>(width: u32, height: u32, background: Rgba<u8>, tiles: I) -> CoreResult<RgbaImage>
where
    I: IntoIterator<Item = CoreResult<(RgbaImage, u32, u32)>>,
    I::IntoIter: ExactSizeIterator,
{
    let mut tiles = tiles.into_iter();
    let first = if tiles.len() == 1 {
        let (image, x, y) = tiles.next().expect("length checked above")?;
        if x == 0 && y == 0 && image.width() == width && image.height() == height {
            return Ok(image);
        }
        Some((image, x, y))
    } else {
        None
    };
    // `RgbaImage::new` takes zeroed memory straight from the allocator.
    let mut canvas = if background.0 == [0; 4] {
        RgbaImage::new(width, height)
    } else {
        RgbaImage::from_pixel(width, height, background)
    };
    let canvas_stride = width as usize * 4;
    for tile in first.map(Ok).into_iter().chain(tiles) {
        let (image, x, y) = tile?;
        let row_bytes = image.width().min(width.saturating_sub(x)) as usize * 4;
        if row_bytes == 0 {
            continue;
        }
        let left = x as usize * 4;
        let destination = canvas.chunks_exact_mut(canvas_stride).skip(y as usize);
        for (target, source) in destination.zip(image.chunks_exact(image.width() as usize * 4)) {
            target[left..left + row_bytes].copy_from_slice(&source[..row_bytes]);
        }
    }
    Ok(canvas)
}

pub fn apply_capture_caps(
    image: RgbaImage,
    geometry: &mut FrameGeometry,
    caps: &CaptureCaps,
) -> CoreResult<RgbaImage> {
    let (source_width, source_height) = image.dimensions();
    let image = apply_image_caps(image, caps)?;
    if image.width() != source_width || image.height() != source_height {
        geometry.scaled(
            f64::from(image.width()) / f64::from(source_width),
            f64::from(image.height()) / f64::from(source_height),
            image.width(),
            image.height(),
        );
    }
    Ok(image)
}

pub fn apply_image_caps(mut image: RgbaImage, caps: &CaptureCaps) -> CoreResult<RgbaImage> {
    let (width, height) = capped_dimensions(image.width(), image.height(), caps)?;
    if width != image.width() || height != image.height() {
        image = image::imageops::resize(&image, width, height, FilterType::Triangle);
    }
    Ok(image)
}

fn capped_dimensions(
    source_width: u32,
    source_height: u32,
    caps: &CaptureCaps,
) -> CoreResult<(u32, u32)> {
    if source_width == 0 || source_height == 0 {
        return Err(DesktopError::capture_failed(
            "capture returned an empty image",
        ));
    }
    if caps.max_width == Some(0) || caps.max_height == Some(0) {
        return Err(DesktopError::invalid_target(
            "capture caps must be greater than zero",
        ));
    }
    let mut ratio = 1.0f64;
    if let Some(max_width) = caps.max_width {
        ratio = ratio.min(f64::from(max_width) / f64::from(source_width));
    }
    if let Some(max_height) = caps.max_height {
        ratio = ratio.min(f64::from(max_height) / f64::from(source_height));
    }
    let width = (f64::from(source_width) * ratio).round().max(1.0) as u32;
    let height = (f64::from(source_height) * ratio).round().max(1.0) as u32;
    if u64::from(width) * u64::from(height) > MAX_COMPOSITE_PIXELS {
        return Err(DesktopError::capture_failed(format!(
            "composite {width}x{height} exceeds the native safety limit"
        )));
    }
    Ok((width, height))
}

pub fn encode_png(image: RgbaImage) -> CoreResult<Vec<u8>> {
    write_png(&DynamicImage::ImageRgba8(image))
}

/// Only immutable pixels cross threads. Native work stays on the calling worker,
/// and encoding errors take precedence even when the snapshot also fails.
pub(super) fn encode_png_during<T>(
    image: RgbaImage,
    snapshot: impl FnOnce() -> T,
) -> CoreResult<(Vec<u8>, T)> {
    let image = DynamicImage::ImageRgba8(image);
    std::thread::scope(|scope| {
        let encode = || write_png(&image);
        let Ok(worker) = std::thread::Builder::new().spawn_scoped(scope, encode) else {
            return Ok((encode()?, snapshot()));
        };
        let result = snapshot();
        let png = worker
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic))?;
        Ok((png, result))
    })
}

fn write_png(image: &DynamicImage) -> CoreResult<Vec<u8>> {
    let mut png = Vec::with_capacity(image.as_bytes().len() / 2);
    image
        .write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
        .map_err(|error| DesktopError::capture_failed(format!("PNG encoding failed: {error}")))?;
    Ok(png)
}

#[cfg(test)]
mod tests;
