//! Fast, zero-dependency RGBA frame diffing and fingerprinting for change-aware
//! waiting (`win.waitUntil`) and redundant-screenshot deduplication.

use image::RgbaImage;

use super::types::{CaptureRegion, FrameDiffResult};

/// Per-channel delta ignored as subpixel/compositor jitter.
const CHANNEL_TOLERANCE: u8 = 4;

/// Computes a fast 64-bit FNV-1a fingerprint over an adaptive grid of pixels.
/// Quantizes RGB channels to 5 bits so 1-bit compositor jitter produces stable
/// fingerprints while real UI updates change immediately.
pub(crate) fn fingerprint(image: &RgbaImage) -> String {
    const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const FNV_PRIME: u64 = 0x0100_0000_01b3;

    let (w, h) = image.dimensions();
    let mut hash = FNV_OFFSET;
    let mix = |h: &mut u64, byte: u8| {
        *h ^= u64::from(byte);
        *h = h.wrapping_mul(FNV_PRIME);
    };
    for byte in w.to_le_bytes().into_iter().chain(h.to_le_bytes()) {
        mix(&mut hash, byte);
    }
    if w == 0 || h == 0 {
        return format!("{hash:016x}");
    }
    let step_x = (w / 64).max(1);
    let step_y = (h / 64).max(1);
    let raw = image.as_raw();
    let stride = w as usize * 4;
    let mut y = 0u32;
    while y < h {
        let row = &raw[y as usize * stride..(y as usize + 1) * stride];
        let mut x = 0u32;
        while x < w {
            let idx = x as usize * 4;
            mix(&mut hash, row[idx] >> 3);
            mix(&mut hash, row[idx + 1] >> 3);
            mix(&mut hash, row[idx + 2] >> 3);
            x += step_x;
        }
        y += step_y;
    }
    format!("{hash:016x}")
}

/// Compares `before` and `after` RGBA frames and reports changed pixel ratio
/// and bounding box without PNG encoding.
pub(crate) fn compare_frames(before: &RgbaImage, after: &RgbaImage) -> FrameDiffResult {
    let (w, h) = after.dimensions();
    let fp = fingerprint(after);
    if w == 0 || h == 0 {
        return FrameDiffResult {
            changed: false,
            change_ratio: 0.0,
            changed_region: None,
            width: w,
            height: h,
            fingerprint: fp,
        };
    }
    if before.dimensions() != (w, h) {
        return FrameDiffResult {
            changed: true,
            change_ratio: 1.0,
            changed_region: Some(CaptureRegion {
                x: 0.0,
                y: 0.0,
                width: f64::from(w),
                height: f64::from(h),
            }),
            width: w,
            height: h,
            fingerprint: fp,
        };
    }
    // Use a 2px stride on large (>1 MP) frames so polling stays sub-millisecond.
    let step: u32 = if u64::from(w) * u64::from(h) > 1_000_000 {
        2
    } else {
        1
    };
    let a = before.as_raw();
    let b = after.as_raw();
    let row_bytes = w as usize * 4;
    let mut total_samples = 0u64;
    let mut changed_samples = 0u64;
    let mut min_x = u32::MAX;
    let mut min_y = u32::MAX;
    let mut max_x = 0u32;
    let mut max_y = 0u32;

    let mut y = 0u32;
    while y < h {
        let row_offset = y as usize * row_bytes;
        let mut x = 0u32;
        while x < w {
            let idx = row_offset + x as usize * 4;
            let dr = a[idx].abs_diff(b[idx]);
            let dg = a[idx + 1].abs_diff(b[idx + 1]);
            let db = a[idx + 2].abs_diff(b[idx + 2]);
            total_samples += 1;
            if dr > CHANNEL_TOLERANCE || dg > CHANNEL_TOLERANCE || db > CHANNEL_TOLERANCE {
                changed_samples += 1;
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
            }
            x += step;
        }
        y += step;
    }

    let change_ratio = if total_samples == 0 {
        0.0
    } else {
        changed_samples as f64 / total_samples as f64
    };
    let changed = changed_samples > 0;
    let changed_region = changed.then(|| {
        let rw = (max_x - min_x + step).min(w - min_x);
        let rh = (max_y - min_y + step).min(h - min_y);
        CaptureRegion {
            x: f64::from(min_x),
            y: f64::from(min_y),
            width: f64::from(rw),
            height: f64::from(rh),
        }
    });
    FrameDiffResult {
        changed,
        change_ratio,
        changed_region,
        width: w,
        height: h,
        fingerprint: fp,
    }
}

#[cfg(test)]
mod tests;
