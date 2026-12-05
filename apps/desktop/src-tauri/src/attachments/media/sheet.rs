//! Contact sheets: video frames tiled in time order, each under a strip naming its number and
//! time, so one image covers a stretch of video and the model can cite what it saw and when.
//! Labels use a tiny built-in bitmap font; FFmpeg builds without `drawtext` still get them.

/// One frame, already scaled and padded to the cell size as packed RGB.
pub(crate) struct Cell {
    pub rgb: Vec<u8>,
    pub label: String,
    /// Picked because the picture changed there; its strip is drawn in the accent colour.
    pub marked: bool,
}

const SCALE: usize = 2;
const PAD: usize = 5;
/// Height of the label strip above each frame.
pub(crate) const STRIP: usize = 7 * SCALE + 2 * PAD;
const GAP: usize = 6;
const BACKGROUND: [u8; 3] = [17, 17, 17];
const STRIP_PLAIN: [u8; 3] = [38, 38, 38];
const STRIP_MARKED: [u8; 3] = [194, 65, 12];
const INK: [u8; 3] = [245, 245, 245];

/// 5×7 glyphs, one byte per row, bit 4 the leftmost pixel.
fn glyph(c: char) -> Option<[u8; 7]> {
    Some(match c {
        '0' => [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
        '1' => [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
        '2' => [0x0E, 0x11, 0x01, 0x02, 0x04, 0x08, 0x1F],
        '3' => [0x1F, 0x02, 0x04, 0x02, 0x01, 0x11, 0x0E],
        '4' => [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
        '5' => [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
        '6' => [0x06, 0x08, 0x10, 0x1E, 0x11, 0x11, 0x0E],
        '7' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        '8' => [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
        '9' => [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C],
        ':' => [0x00, 0x0C, 0x0C, 0x00, 0x0C, 0x0C, 0x00],
        '.' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x0C, 0x0C],
        '#' => [0x0A, 0x0A, 0x1F, 0x0A, 0x1F, 0x0A, 0x0A],
        '-' => [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00],
        's' => [0x00, 0x00, 0x0E, 0x10, 0x0E, 0x01, 0x1E],
        ' ' => [0; 7],
        _ => return None,
    })
}

fn fill(buf: &mut [u8], width: usize, x: usize, y: usize, w: usize, h: usize, color: [u8; 3]) {
    for row in y..y + h {
        for col in x..x + w {
            let at = (row * width + col) * 3;
            buf[at..at + 3].copy_from_slice(&color);
        }
    }
}

/// Draw `text` with its top-left at (x, y), clipped to `max_x`.
fn text(buf: &mut [u8], width: usize, x: usize, y: usize, max_x: usize, text: &str) {
    let mut left = x;
    for c in text.chars() {
        let Some(rows) = glyph(c) else { continue };
        if left + 5 * SCALE > max_x {
            break;
        }
        for (r, bits) in rows.iter().enumerate() {
            for b in 0..5 {
                if bits & (0x10 >> b) != 0 {
                    fill(
                        buf,
                        width,
                        left + b * SCALE,
                        y + r * SCALE,
                        SCALE,
                        SCALE,
                        INK,
                    );
                }
            }
        }
        left += 6 * SCALE;
    }
}

/// Tile `cells` (each `cw`×`ch`) `columns` across. Returns width, height and packed RGB.
pub(crate) fn compose(
    cells: &[Cell],
    cw: usize,
    ch: usize,
    columns: usize,
) -> (usize, usize, Vec<u8>) {
    let columns = columns.clamp(1, cells.len().max(1));
    let rows = cells.len().div_ceil(columns).max(1);
    let width = GAP + columns * (cw + GAP);
    let height = GAP + rows * (STRIP + ch + GAP);
    let mut buf = vec![0u8; width * height * 3];
    fill(&mut buf, width, 0, 0, width, height, BACKGROUND);
    for (i, cell) in cells.iter().enumerate() {
        let x = GAP + (i % columns) * (cw + GAP);
        let y = GAP + (i / columns) * (STRIP + ch + GAP);
        fill(
            &mut buf,
            width,
            x,
            y,
            cw,
            STRIP,
            if cell.marked {
                STRIP_MARKED
            } else {
                STRIP_PLAIN
            },
        );
        text(&mut buf, width, x + PAD, y + PAD, x + cw, &cell.label);
        if cell.rgb.len() == cw * ch * 3 {
            for row in 0..ch {
                let to = ((y + STRIP + row) * width + x) * 3;
                buf[to..to + cw * 3].copy_from_slice(&cell.rgb[row * cw * 3..(row + 1) * cw * 3]);
            }
        }
    }
    (width, height, buf)
}

/// `m:ss.s`, the label time.
pub(crate) fn label_clock(secs: f64) -> String {
    let tenths = (secs.max(0.0) * 10.0).round() as u64;
    format!("{}:{:02}.{}", tenths / 600, (tenths / 10) % 60, tenths % 10)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cells_tile_in_reading_order_under_their_strips() {
        let cell = |v: u8, marked| Cell {
            rgb: vec![v; 4 * 2 * 3],
            label: "#1".into(),
            marked,
        };
        let (w, h, buf) = compose(
            &[cell(100, false), cell(200, true), cell(50, false)],
            4,
            2,
            2,
        );
        assert_eq!((w, h), (GAP + 2 * (4 + GAP), GAP + 2 * (STRIP + 2 + GAP)));
        let px = |x: usize, y: usize| buf[(y * w + x) * 3];
        assert_eq!(
            px(GAP, GAP + STRIP),
            100,
            "first cell sits top-left, below its strip"
        );
        assert_eq!(
            px(GAP + 4 + GAP, GAP + STRIP),
            200,
            "second cell is to its right"
        );
        assert_eq!(
            px(GAP, 2 * GAP + STRIP + 2 + STRIP),
            50,
            "third starts the next row"
        );
        assert_eq!(
            buf[((GAP + 4 + GAP) + (GAP) * w) * 3..][..3],
            STRIP_MARKED,
            "a marked cell's strip is the accent"
        );
        assert_eq!(px(0, 0), BACKGROUND[0]);
    }

    #[test]
    fn labels_draw_known_glyphs_and_clip_to_the_cell() {
        let mut buf = vec![0u8; 40 * 20 * 3];
        text(&mut buf, 40, 0, 0, 40, "1x1");
        // '1' has its middle column set on the top row; 'x' is skipped, not drawn as a box.
        assert_eq!(buf[(2 * SCALE) * 3], INK[0]);
        assert_eq!(label_clock(9.51), "0:09.5");
        assert_eq!(label_clock(83.44), "1:23.4");
    }
}
