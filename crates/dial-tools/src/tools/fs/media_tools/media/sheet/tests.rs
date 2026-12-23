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
