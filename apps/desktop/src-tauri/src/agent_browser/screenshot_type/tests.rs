use super::Bounds;
use crate::agent_browser::screenshot_wire::crop_type;

const FRAME: Bounds = Bounds {
    viewport: [8, 6],
    edges: [1, 1, 7, 5],
    scale: 1.5,
    frame: 1,
};

#[test]
fn fractional_scale_excludes_every_surrounding_pixel() {
    for color in [png::ColorType::Rgb, png::ColorType::Rgba] {
        let channels = color.samples();
        let mut pixels = vec![0xee; 12 * 9 * channels];
        for row in pixels.chunks_exact_mut(12 * channels).skip(2).take(5) {
            row[2 * channels..10 * channels].fill(0x44);
        }
        let mut source = Vec::new();
        let mut encoder = png::Encoder::new(&mut source, 12, 9);
        encoder.set_color(color);
        encoder
            .write_header()
            .unwrap()
            .write_image_data(&pixels)
            .unwrap();
        let result = crop_type(&source, FRAME).unwrap();
        let mut reader = png::Decoder::new(std::io::Cursor::new(result))
            .read_info()
            .unwrap();
        let mut output = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut output).unwrap();
        assert_eq!((info.width, info.height), (8, 5));
        assert_eq!(output, vec![0x44; 8 * 5 * channels]);
    }
}

#[test]
fn rejects_outside_empty_and_resized_viewports() {
    for edges in [
        [1, 1, 9, 5],
        [1, 1, 7, 7],
        [1, 4, 7, 4],
        [5, 1, 4, 5],
        [0, 0, 1, 1],
    ] {
        assert!(Bounds { edges, ..FRAME }.map(8, 6).is_err(), "{edges:?}");
    }
    assert!(FRAME.map(20, 6).is_err());
    assert!(FRAME.map(0, 0).is_err());
    assert!(crop_type(b"not a png", FRAME).is_err());
}
