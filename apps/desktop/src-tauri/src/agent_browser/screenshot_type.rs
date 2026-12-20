//! Validate the visible host frame on both sides of the asynchronous native snapshot.
use tauri::{Runtime, Webview};

#[derive(Clone, Copy, Debug, PartialEq, serde::Deserialize)]
pub(super) struct Bounds {
    viewport: [u32; 2],
    edges: [u32; 4],
    scale: f64,
    frame: u64,
}

impl Bounds {
    /// CSS pixels differ from native points (page zoom) and pixels (monitor scale).
    /// Use actual snapshot dimensions, round inward and reject inconsistent aspect ratios.
    pub(super) fn map(self, width: u32, height: u32) -> Result<[u32; 4], String> {
        let [vw, vh] = self.viewport;
        let [l, t, r, b] = self.edges;
        let invalid = "The Type viewport changed or is clipped; try again once it settles";
        if l >= r || t >= b || r > vw || b > vh || width == 0 || height == 0 {
            return Err(invalid.into());
        }
        let sx = f64::from(width) / f64::from(vw);
        let sy = f64::from(height) / f64::from(vh);
        // Allow one CSS pixel of rounding on each dimension of innerWidth/Height.
        if (sx - sy).abs() * f64::from(vw.min(vh)) > sx + sy {
            return Err(invalid.into());
        }
        let x = (f64::from(l) * sx).ceil() as u32;
        let y = (f64::from(t) * sy).ceil() as u32;
        let right = (f64::from(r) * sx).floor() as u32;
        let bottom = (f64::from(b) * sy).floor() as u32;
        if right.saturating_sub(x) < 2 || bottom.saturating_sub(y) < 2 {
            return Err(invalid.into());
        }
        Ok([x, y, right - x, bottom - y])
    }
}

pub(super) fn capture<R: Runtime>(
    view: &Webview<R>,
    id: &str,
    preview: bool,
) -> Result<Vec<u8>, String> {
    let script = format!("({TYPE_RECT})({}, {preview})", serde_json::json!(id));
    let bounds = || -> Result<Bounds, String> {
        let raw = crate::browser::eval_view_raw(view, &script, super::SCRIPT_TIMEOUT)?;
        serde_json::from_value(crate::browser::unwrap_json(&raw)?).map_err(|_| {
            "Open the requested Type and close any overlays before taking a screenshot".to_owned()
        })
    };
    let before = bounds()?;
    #[cfg(target_os = "macos")]
    let png = super::screenshot::capture(view, Some(before))?;
    #[cfg(target_os = "linux")]
    let png = super::screenshot_linux::capture(view, before)?;
    #[cfg(windows)]
    let png = super::screenshot_windows::capture(view)?;
    if bounds()? != before {
        return Err("The Type view changed during capture; try again once it settles".into());
    }
    // WebView2 CapturePreview always returns the whole webview. Never forward those bytes.
    #[cfg(windows)]
    let png = super::screenshot_wire::crop_type(&png, before)?;
    Ok(png)
}

const TYPE_RECT: &str = r#"(id, preview) => {
  const matches = Array.from(document.querySelectorAll('[data-type-capture]')).filter(el =>
    el.dataset.typeCapture === id && el.hasAttribute('data-type-preview') === preview);
  const canvas = matches.length === 1 && matches[0];
  const frame = canvas && canvas.querySelector('iframe');
  if (!frame || canvas.closest('[hidden], [inert]') || document.visibilityState !== 'visible' ||
      (window.visualViewport && visualViewport.scale !== 1)) return 'null';
  for (let el = frame; el; el = el.parentElement) {
    const style = getComputedStyle(el);
    if (style.visibility !== 'visible' || style.opacity !== '1') return 'null';
  }
  const {left, top, right, bottom} = frame.getBoundingClientRect();
  const box = canvas.getBoundingClientRect();
  if (left < -0.5 || top < -0.5 || right > innerWidth + 0.5 || bottom > innerHeight + 0.5 ||
      left < box.left - 0.5 || top < box.top - 0.5 || right > box.right + 0.5 || bottom > box.bottom + 0.5) return 'null';
  // Keep a CSS pixel inside the frame to exclude fractional boundaries at non-default zoom.
  const x = Math.ceil(left + 1), y = Math.ceil(top + 1), r = Math.floor(right - 1), b = Math.floor(bottom - 1);
  if (r - x < 2 || b - y < 2) return 'null';
  const inside = (px, py) => {
    const hit = document.elementFromPoint(px, py);
    return hit === frame || (preview && hit === canvas);
  };
  const dx = Math.min(16, (r - x) / 2), dy = Math.min(16, (b - y) / 2);
  if (![x + dx, (x + r) / 2, r - dx].every(px => [y + dy, (y + b) / 2, b - dy].every(py => inside(px, py)))) return 'null';
  // Include even pointer-transparent overlays (e.g. fading notifications) in hit
  // tests. Remove the temporary rule synchronously before any input can dispatch.
  const probe = document.createElement('style');
  probe.textContent = 'body * { pointer-events:auto !important }';
  document.head.append(probe);
  try {
    if (!probe.sheet) return 'null';
    // A small floating menu can miss a fixed sample grid.
    for (const el of document.body.querySelectorAll('*')) {
      if (el.contains(frame)) continue;
      const rect = el.getBoundingClientRect();
      const x1 = Math.max(x, rect.left), x2 = Math.min(r, rect.right);
      const y1 = Math.max(y, rect.top), y2 = Math.min(b, rect.bottom);
      if (x1 >= x2 || y1 >= y2) continue;
      if (!inside((x1 + x2) / 2, (y1 + y2) / 2)) return 'null';
    }
  } finally { probe.remove(); }
  frame.__dialCaptureId ??= window.__dialCaptureSeq = (window.__dialCaptureSeq || 0) + 1;
  return JSON.stringify({viewport:[innerWidth, innerHeight], edges:[x,y,r,b], scale:devicePixelRatio, frame:frame.__dialCaptureId});
}"#;

#[cfg(test)]
mod tests;
