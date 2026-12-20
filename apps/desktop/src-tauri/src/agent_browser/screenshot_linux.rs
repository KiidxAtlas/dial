//! WebKitGTK returns the visible webview as a Cairo image. Copy just the Type's pixels
//! on the GTK thread; the surface must never leave that thread.
use std::{sync::mpsc, time::Duration};

use cairo::{Context, Format, ImageSurface};
use tauri::{Runtime, Webview};
use webkit2gtk::{SnapshotOptions, SnapshotRegion, WebViewExt, gio};

use super::screenshot_type::Bounds;

pub(super) fn capture<R: Runtime>(view: &Webview<R>, bounds: Bounds) -> Result<Vec<u8>, String> {
    let (tx, rx) = mpsc::channel();
    view.with_webview(move |platform| {
        platform.inner().snapshot(
            SnapshotRegion::Visible,
            SnapshotOptions::NONE,
            None::<&gio::Cancellable>,
            move |result| {
                let png = result
                    .map_err(|e| e.to_string())
                    .and_then(|surface| crop(surface, bounds));
                let _ = tx.send(png);
            },
        );
    })
    .map_err(|e| e.to_string())?;
    rx.recv_timeout(Duration::from_secs(10))
        .map_err(|_| "WebKitGTK did not return a screenshot".to_owned())?
}

fn crop(surface: cairo::Surface, bounds: Bounds) -> Result<Vec<u8>, String> {
    let image = ImageSurface::try_from(surface).map_err(|_| "Expected an image from WebKitGTK")?;
    let [x, y, width, height] = bounds.map(image.width() as u32, image.height() as u32)?;
    if u64::from(width) * u64::from(height) > 32 * 1024 * 1024 {
        return Err("Type screenshot exceeds the decoded image limit".into());
    }
    // The crop is already in device pixels, including any monitor scaling.
    image.set_device_scale(1.0, 1.0);
    image.set_device_offset(0.0, 0.0);
    let output = ImageSurface::create(Format::ARgb32, width as i32, height as i32)
        .map_err(|e| e.to_string())?;
    let context = Context::new(&output).map_err(|e| e.to_string())?;
    context
        .set_source_surface(&image, -f64::from(x), -f64::from(y))
        .and_then(|()| context.paint())
        .map_err(|e| e.to_string())?;
    let mut png = Vec::new();
    output.write_to_png(&mut png).map_err(|e| e.to_string())?;
    super::screenshot_wire::check_source_size(png.len() as u64)?;
    Ok(png)
}
