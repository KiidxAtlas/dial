//! Set-of-Mark accessibility overlay rendering for screenshots.
//!
//! Draws high-contrast bounding boxes and ref labels (e.g. `e12`) for visible
//! interactive accessibility elements directly onto a captured RGBA frame so
//! vision models can ground targets without zoom retries.
//!
//! Features:
//! - Content-aware priority selection so dense web navbars/sidebars do not
//!   starve main-viewport controls when the 80-mark cap is reached.
//! - Near-duplicate box deduplication (IoU > 0.85) and multi-anchor badge
//!   collision avoidance so adjacent toolbar labels stay legible.
//! - Fast visual contrast-region fallback (`v1`..`vN`) when an application's
//!   accessibility tree is sparse (e.g. canvas, WebGL, PDF, or remote VMs).

use image::{Rgba, RgbaImage};

use super::{
    frame::FrameGeometry,
    types::{AxNode, AxTreeRow, VisualRegion},
};

/// Upper bound on drawn AX marks so dense web pages remain legible.
const MAX_MARKS: usize = 80;
/// Upper bound on visual fallback marks on sparse-AX surfaces.
const MAX_VISUAL_MARKS: usize = 40;
/// Trigger visual contrast-region fallback when fewer than this many AX marks exist.
const SPARSE_AX_THRESHOLD: usize = 5;
/// Minimum rendered box dimension in pixels to avoid annotating 1px spacers.
const MIN_BOX_PX: u32 = 8;

/// High-contrast color palette cycled across AX marks to separate neighbors.
const PALETTE: [Rgba<u8>; 6] = [
    Rgba([220, 38, 38, 255]),  // red
    Rgba([37, 99, 235, 255]),  // blue
    Rgba([5, 150, 105, 255]),  // emerald
    Rgba([217, 119, 6, 255]),  // amber
    Rgba([147, 51, 234, 255]), // purple
    Rgba([8, 145, 178, 255]),  // cyan
];

/// Distinct color for visual-fallback marks (`v1`, `v2`, ...) so models can
/// tell them apart from native AX refs (`e1`, `e2`, ...).
const VISUAL_COLOR: Rgba<u8> = Rgba([190, 24, 93, 255]); // rose/magenta
const LABEL_FG: Rgba<u8> = Rgba([255, 255, 255, 255]);

/// Roles that represent actionable controls worth marking on a screenshot.
fn is_interactive_role(role: &str) -> bool {
    matches!(
        role.to_ascii_lowercase().as_str(),
        "button"
            | "link"
            | "textfield"
            | "textarea"
            | "searchfield"
            | "combobox"
            | "checkbox"
            | "radio"
            | "radiobutton"
            | "switch"
            | "tab"
            | "menuitem"
            | "menubutton"
            | "popupbutton"
            | "slider"
            | "stepper"
            | "disclosure"
            | "row"
            | "cell"
            | "option"
            | "listitem"
            | "treeitem"
    )
}

/// Returns whether `node` should receive a visual mark on an annotated frame.
fn should_mark(node: &AxNode) -> bool {
    if !node.enabled {
        return false;
    }
    if is_interactive_role(&node.role) {
        return true;
    }
    node.actions.as_ref().is_some_and(|actions| {
        actions
            .iter()
            .any(|action| matches!(action.as_str(), "AXPress" | "press" | "invoke" | "click"))
    })
}

#[derive(Clone)]
struct Candidate {
    ref_: String,
    px: u32,
    py: u32,
    pw: u32,
    ph: u32,
    score: i32,
    depth: usize,
}

fn priority_score(node: &AxNode, py: u32, img_h: u32) -> i32 {
    let mut score = 0i32;
    if node.focused {
        score += 40;
    }
    let role = node.role.to_ascii_lowercase();
    match role.as_str() {
        "textfield" | "textarea" | "searchfield" | "combobox" => score += 28,
        "button" | "link" | "checkbox" | "radio" | "radiobutton" | "switch" | "tab"
        | "menuitem" | "menubutton" | "popupbutton" => score += 20,
        _ => score += 8,
    }
    let has_label = node.title.as_deref().is_some_and(|s| !s.trim().is_empty())
        || node.value.as_deref().is_some_and(|s| !s.trim().is_empty())
        || node
            .description
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty());
    if has_label {
        score += 15;
    }
    // Favor main-viewport controls over top-edge chrome/menu bars so dense web
    // headers don't exhaust MAX_MARKS before the content area.
    let chrome_band = (img_h / 10).min(80);
    if py >= chrome_band {
        score += 15;
    }
    if node.actions.as_ref().is_some_and(|actions| {
        actions
            .iter()
            .any(|action| matches!(action.as_str(), "AXPress" | "press" | "invoke" | "click"))
    }) {
        score += 5;
    }
    score
}

fn rect_overlap_area(a: (u32, u32, u32, u32), b: (u32, u32, u32, u32)) -> u64 {
    let x1 = a.0.max(b.0);
    let y1 = a.1.max(b.1);
    let x2 = a.0.saturating_add(a.2).min(b.0.saturating_add(b.2));
    let y2 = a.1.saturating_add(a.3).min(b.1.saturating_add(b.3));
    if x2 <= x1 || y2 <= y1 {
        0
    } else {
        u64::from(x2 - x1) * u64::from(y2 - y1)
    }
}

fn iou(a: (u32, u32, u32, u32), b: (u32, u32, u32, u32)) -> f64 {
    let inter = rect_overlap_area(a, b);
    if inter == 0 {
        return 0.0;
    }
    let area_a = u64::from(a.2) * u64::from(a.3);
    let area_b = u64::from(b.2) * u64::from(b.3);
    let union = area_a + area_b - inter;
    if union == 0 {
        0.0
    } else {
        inter as f64 / union as f64
    }
}

/// Draws prioritized, collision-avoided AX marks onto `image`, returning the
/// number of AX marks drawn.
#[cfg(test)]
pub(crate) fn draw_ax_marks(
    image: &mut RgbaImage,
    geometry: &FrameGeometry,
    rows: &[AxTreeRow],
) -> usize {
    draw_ax_marks_with_badges(image, geometry, rows, &mut Vec::new())
}

fn draw_ax_marks_with_badges(
    image: &mut RgbaImage,
    geometry: &FrameGeometry,
    rows: &[AxTreeRow],
    placed_badges: &mut Vec<(u32, u32, u32, u32)>,
) -> usize {
    let (img_w, img_h) = image.dimensions();
    if img_w == 0 || img_h == 0 {
        return 0;
    }
    let max_area = (u64::from(img_w) * u64::from(img_h) * 85) / 100;
    let mut candidates = Vec::new();
    for row in rows {
        let node = &row.node;
        if !should_mark(node) {
            continue;
        }
        let (Some(x), Some(y), Some(w), Some(h)) = (node.x, node.y, node.width, node.height) else {
            continue;
        };
        let Some((px, py, pw, ph)) = geometry.map_rect_to_pixels(x, y, w, h) else {
            continue;
        };
        if pw < MIN_BOX_PX || ph < MIN_BOX_PX {
            continue;
        }
        if u64::from(pw) * u64::from(ph) > max_area {
            continue;
        }
        let score = priority_score(node, py, img_h);
        candidates.push(Candidate {
            ref_: node.ref_.clone(),
            px,
            py,
            pw,
            ph,
            score,
            depth: row.depth,
        });
    }

    // Sort by priority (highest first, deeper child preferred on ties) and deduplicate
    // near-identical overlapping boxes (IoU > 0.85).
    candidates.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| b.depth.cmp(&a.depth))
            .then_with(|| a.py.cmp(&b.py))
            .then_with(|| a.px.cmp(&b.px))
    });
    let mut selected: Vec<Candidate> = Vec::with_capacity(candidates.len().min(MAX_MARKS));
    for cand in candidates {
        if selected.len() >= MAX_MARKS {
            break;
        }
        let rect = (cand.px, cand.py, cand.pw, cand.ph);
        if selected
            .iter()
            .any(|existing| iou((existing.px, existing.py, existing.pw, existing.ph), rect) > 0.85)
        {
            continue;
        }
        selected.push(cand);
    }

    // Sort top-to-bottom, left-to-right for predictable palette cycling and scanning.
    selected.sort_by(|a, b| a.py.cmp(&b.py).then_with(|| a.px.cmp(&b.px)));

    for (index, cand) in selected.iter().enumerate() {
        let color = PALETTE[index % PALETTE.len()];
        draw_rect_outline(image, cand.px, cand.py, cand.pw, cand.ph, 2, color);
        draw_label_badge_avoiding(
            image,
            (cand.px, cand.py, cand.pw, cand.ph),
            &cand.ref_,
            color,
            placed_badges,
        );
    }
    selected.len()
}

/// Annotates `image` with AX marks and, when the AX tree is sparse
/// (`< SPARSE_AX_THRESHOLD` marks), runs a fast visual contrast-region fallback
/// (`v1`..`vN`) so canvas, WebGL, PDF, and VM surfaces still receive clickable
/// Set-of-Mark targets.
pub(crate) fn annotate_frame(
    image: &mut RgbaImage,
    geometry: &FrameGeometry,
    rows: &[AxTreeRow],
) -> Vec<VisualRegion> {
    let mut placed_badges = Vec::new();
    let ax_drawn = draw_ax_marks_with_badges(image, geometry, rows, &mut placed_badges);
    if ax_drawn >= SPARSE_AX_THRESHOLD {
        return Vec::new();
    }
    let regions = detect_visual_regions(image);
    for region in &regions {
        draw_rect_outline(
            image,
            region.x,
            region.y,
            region.width,
            region.height,
            2,
            VISUAL_COLOR,
        );
        draw_label_badge_avoiding(
            image,
            (region.x, region.y, region.width, region.height),
            &region.id,
            VISUAL_COLOR,
            &mut placed_badges,
        );
    }
    regions
}

/// Fast, pure-Rust visual UI-control detector for sparse-AX frames.
///
/// Groups high-contrast 4×4 pixel cells (dilated horizontally to keep words and
/// button labels intact) into connected bounding boxes of plausible UI control
/// dimensions.
pub(crate) fn detect_visual_regions(image: &RgbaImage) -> Vec<VisualRegion> {
    const CELL: u32 = 4;
    const LUMA_RANGE_THRESHOLD: u8 = 28;
    const MIN_W: u32 = 16;
    const MIN_H: u32 = 12;

    let (img_w, img_h) = image.dimensions();
    if img_w < MIN_W || img_h < MIN_H {
        return Vec::new();
    }
    let gw = (img_w / CELL) as usize;
    let gh = (img_h / CELL) as usize;
    if gw == 0 || gh == 0 {
        return Vec::new();
    }
    let raw = image.as_raw();
    let stride = img_w as usize * 4;
    let mut active = vec![false; gw * gh];
    let mut cell_luma = vec![0u8; gw * gh];

    for gy in 0..gh {
        let py0 = gy * CELL as usize;
        for gx in 0..gw {
            let px0 = gx * CELL as usize;
            let mut min_luma = 255u8;
            let mut max_luma = 0u8;
            let mut sum_luma = 0u32;
            for dy in 0..CELL as usize {
                let row = &raw[(py0 + dy) * stride..];
                for dx in 0..CELL as usize {
                    let idx = (px0 + dx) * 4;
                    // Fast integer luma approximation: (77*R + 150*G + 29*B) >> 8
                    let luma = ((u32::from(row[idx]) * 77
                        + u32::from(row[idx + 1]) * 150
                        + u32::from(row[idx + 2]) * 29)
                        >> 8) as u8;
                    min_luma = min_luma.min(luma);
                    max_luma = max_luma.max(luma);
                    sum_luma += u32::from(luma);
                }
            }
            let idx = gy * gw + gx;
            cell_luma[idx] = (sum_luma / (CELL * CELL)) as u8;
            if max_luma.saturating_sub(min_luma) >= LUMA_RANGE_THRESHOLD {
                active[idx] = true;
            }
        }
    }

    // Also mark cell boundaries where adjacent cells have a sharp contrast step
    // so crisp buttons/cards aligned to the 4px grid are always detected.
    for gy in 0..gh {
        let row = gy * gw;
        for gx in 0..gw {
            let idx = row + gx;
            let l = cell_luma[idx];
            if (gx + 1 < gw && l.abs_diff(cell_luma[idx + 1]) >= LUMA_RANGE_THRESHOLD)
                || (gy + 1 < gh && l.abs_diff(cell_luma[idx + gw]) >= LUMA_RANGE_THRESHOLD)
            {
                active[idx] = true;
            }
        }
    }

    // Horizontal 1-cell dilation merges adjacent glyphs/icons into button/word boxes.
    let mut dilated = active.clone();
    for gy in 0..gh {
        let row = gy * gw;
        for gx in 0..gw {
            if active[row + gx] {
                if gx > 0 {
                    dilated[row + gx - 1] = true;
                }
                if gx + 1 < gw {
                    dilated[row + gx + 1] = true;
                }
            }
        }
    }

    let max_w = (img_w * 60 / 100).max(MIN_W);
    let max_h = (img_h * 25 / 100).max(MIN_H);
    let mut visited = vec![false; gw * gh];
    let mut queue = std::collections::VecDeque::new();
    let mut boxes: Vec<(u32, u32, u32, u32)> = Vec::new();

    for sy in 0..gh {
        for sx in 0..gw {
            let start = sy * gw + sx;
            if !dilated[start] || visited[start] {
                continue;
            }
            visited[start] = true;
            queue.push_back((sx, sy));
            let (mut min_x, mut max_x) = (sx, sx);
            let (mut min_y, mut max_y) = (sy, sy);
            while let Some((cx, cy)) = queue.pop_front() {
                min_x = min_x.min(cx);
                max_x = max_x.max(cx);
                min_y = min_y.min(cy);
                max_y = max_y.max(cy);
                let neighbors = [
                    cx.checked_sub(1).map(|nx| (nx, cy)),
                    (cx + 1 < gw).then_some((cx + 1, cy)),
                    cy.checked_sub(1).map(|ny| (cx, ny)),
                    (cy + 1 < gh).then_some((cx, cy + 1)),
                ];
                for (nx, ny) in neighbors.into_iter().flatten() {
                    let ni = ny * gw + nx;
                    if dilated[ni] && !visited[ni] {
                        visited[ni] = true;
                        queue.push_back((nx, ny));
                    }
                }
            }
            let x = (min_x as u32) * CELL;
            let y = (min_y as u32) * CELL;
            let w = ((max_x - min_x + 1) as u32 * CELL).min(img_w - x);
            let h = ((max_y - min_y + 1) as u32 * CELL).min(img_h - y);
            if w >= MIN_W && h >= MIN_H && w <= max_w && h <= max_h && w <= h.saturating_mul(20) {
                boxes.push((x, y, w, h));
            }
        }
    }

    boxes.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
    boxes.truncate(MAX_VISUAL_MARKS);
    boxes
        .into_iter()
        .enumerate()
        .map(|(i, (x, y, width, height))| VisualRegion {
            id: format!("v{}", i + 1),
            x,
            y,
            width,
            height,
            cx: x + width / 2,
            cy: y + height / 2,
        })
        .collect()
}

fn set_pixel(image: &mut RgbaImage, x: u32, y: u32, color: Rgba<u8>) {
    if x < image.width() && y < image.height() {
        image.put_pixel(x, y, color);
    }
}

fn fill_rect(image: &mut RgbaImage, x: u32, y: u32, w: u32, h: u32, color: Rgba<u8>) {
    let x_end = x.saturating_add(w).min(image.width());
    let y_end = y.saturating_add(h).min(image.height());
    for py in y..y_end {
        for px in x..x_end {
            image.put_pixel(px, py, color);
        }
    }
}

fn draw_rect_outline(
    image: &mut RgbaImage,
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    thickness: u32,
    color: Rgba<u8>,
) {
    if w == 0 || h == 0 {
        return;
    }
    let t = thickness.min(w).min(h);
    fill_rect(image, x, y, w, t, color);
    fill_rect(image, x, y + h - t, w, t, color);
    fill_rect(image, x, y, t, h, color);
    fill_rect(image, x + w - t, y, t, h, color);
}

fn draw_label_badge_avoiding(
    image: &mut RgbaImage,
    target_box: (u32, u32, u32, u32),
    label: &str,
    bg: Rgba<u8>,
    placed: &mut Vec<(u32, u32, u32, u32)>,
) {
    const GLYPH_W: u32 = 5;
    const GLYPH_H: u32 = 7;
    const PAD_X: u32 = 3;
    const PAD_Y: u32 = 2;
    const GAP: u32 = 1;

    let chars: Vec<char> = label.chars().take(8).collect();
    if chars.is_empty() {
        return;
    }
    let text_w = chars.len() as u32 * (GLYPH_W + GAP) - GAP;
    let badge_w = text_w + PAD_X * 2;
    let badge_h = GLYPH_H + PAD_Y * 2;
    let max_x = image.width().saturating_sub(badge_w);
    let max_y = image.height().saturating_sub(badge_h);
    let (x, y, w, h) = target_box;

    // Try 5 candidate anchor positions and pick the first with zero overlap
    // against already-placed badges (or the minimum-overlap fallback).
    let anchors = [
        (x.min(max_x), y.saturating_sub(badge_h).min(max_y)),
        (x.min(max_x), y.min(max_y)),
        (
            x.saturating_add(w).saturating_sub(badge_w).min(max_x),
            y.saturating_sub(badge_h).min(max_y),
        ),
        (
            x.saturating_add(w).saturating_sub(badge_w).min(max_x),
            y.min(max_y),
        ),
        (x.min(max_x), y.saturating_add(h).min(max_y)),
    ];
    let mut best = anchors[0];
    let mut best_overlap = u64::MAX;
    for (ax, ay) in anchors {
        let candidate = (ax, ay, badge_w, badge_h);
        let overlap: u64 = placed
            .iter()
            .map(|&p| rect_overlap_area(candidate, p))
            .sum();
        if overlap == 0 {
            best = (ax, ay);
            break;
        }
        if overlap < best_overlap {
            best_overlap = overlap;
            best = (ax, ay);
        }
    }
    let (bx, by) = best;
    placed.push((bx, by, badge_w, badge_h));
    fill_rect(image, bx, by, badge_w, badge_h, bg);

    let mut cursor_x = bx + PAD_X;
    let cursor_y = by + PAD_Y;
    for ch in chars {
        let rows = glyph_5x7(ch);
        for (ry, bits) in rows.iter().enumerate() {
            for rx in 0..GLYPH_W {
                if (bits >> (GLYPH_W - 1 - rx)) & 1 != 0 {
                    set_pixel(image, cursor_x + rx, cursor_y + ry as u32, LABEL_FG);
                }
            }
        }
        cursor_x += GLYPH_W + GAP;
    }
}

/// Minimal 5x7 bitmap font covering ref labels (`e`, `v`, digits `0-9`, and fallback).
const fn glyph_5x7(ch: char) -> [u8; 7] {
    match ch {
        '0' => [
            0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110,
        ],
        '1' => [
            0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110,
        ],
        '2' => [
            0b01110, 0b10001, 0b00001, 0b00110, 0b01000, 0b10000, 0b11111,
        ],
        '3' => [
            0b01110, 0b10001, 0b00001, 0b00110, 0b00001, 0b10001, 0b01110,
        ],
        '4' => [
            0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010,
        ],
        '5' => [
            0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110,
        ],
        '6' => [
            0b00110, 0b01000, 0b10000, 0b11110, 0b10001, 0b10001, 0b01110,
        ],
        '7' => [
            0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000,
        ],
        '8' => [
            0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110,
        ],
        '9' => [
            0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00010, 0b01100,
        ],
        'e' | 'E' => [
            0b00000, 0b00000, 0b01110, 0b10001, 0b11111, 0b10000, 0b01110,
        ],
        'v' | 'V' => [
            0b00000, 0b00000, 0b10001, 0b10001, 0b10001, 0b01010, 0b00100,
        ],
        _ => [
            0b01110, 0b10001, 0b00010, 0b00100, 0b00100, 0b00000, 0b00100,
        ],
    }
}

#[cfg(test)]
mod tests;
