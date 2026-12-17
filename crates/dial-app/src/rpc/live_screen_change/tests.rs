use super::*;
use crate::rpc::RequestError;

#[test]
fn only_inline_bounded_jpeg_pairs_reach_the_role_check() {
    let make_image = |w, h| {
        let mut bytes = Vec::new();
        image::codecs::jpeg::JpegEncoder::new(&mut bytes)
            .encode_image(&image::RgbImage::new(w, h))
            .unwrap();
        bytes
    };
    let bytes = make_image(640, 2);
    let frame = STANDARD.encode(&bytes);
    let mut oversized = bytes;
    oversized.resize(MAX_ENCODED, 0);
    oversized.extend_from_slice(&[0xff, 0xd9]);
    let code = |params| {
        compare(
            &Config::default(),
            &params,
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap_err()
        .downcast::<RequestError>()
        .unwrap()
        .code
    };
    for params in [
        json!({"before":frame}),
        json!({"before":frame,"after":frame,"path":"screen.jpg"}),
        json!({"before":"file:///screen.jpg","after":frame}),
        json!({"before":frame,"after":STANDARD.encode(b"not a JPEG")}),
        json!({"before":STANDARD.encode(oversized),"after":frame}),
        json!({"before":STANDARD.encode(make_image(641, 2)),"after":frame}),
        json!({"before":frame,"after":STANDARD.encode(make_image(2, 641))}),
    ] {
        assert_eq!(code(params), ErrorCode::InvalidParams);
    }
    assert_eq!(
        code(json!({"before":frame,"after":frame})),
        ErrorCode::Refused
    );
}

#[test]
fn only_confident_known_labels_leave_the_engine() {
    for (label, confidence, expected) in [
        ("error", Some(0.9), "error"),
        ("navigation", Some(0.8), "navigation"),
        ("success", Some(1.0), "success"),
        ("success", Some(0.79), "other"),
        ("error", None, "other"),
        ("untrusted output", Some(1.0), "other"),
    ] {
        assert_eq!(
            advice(decision::Choice {
                label: label.into(),
                confidence
            }),
            json!({"label":expected})
        );
    }
}
