use super::{parse_normalized_vision_json, parse_tesseract_tsv};

#[test]
fn parses_vision_normalized_boxes_into_pixel_coords_in_reading_order() {
    let raw = r#"{
        "engine": "apple-vision",
        "lines": [
            {"text": "Bottom Button", "x": 0.5, "y": 0.8, "width": 0.2, "height": 0.1, "confidence": 0.95},
            {"text": "Top Title", "x": 0.1, "y": 0.1, "width": 0.3, "height": 0.05, "confidence": 0.99},
            {"text": "   ", "x": 0.0, "y": 0.0, "width": 0.1, "height": 0.1}
        ]
    }"#;
    let res = parse_normalized_vision_json(raw, 1000, 500).expect("valid Vision OCR JSON");
    assert_eq!(res.engine, "apple-vision");
    assert_eq!(res.lines.len(), 2);
    assert_eq!(res.lines[0].text, "Top Title");
    assert_eq!(
        (
            res.lines[0].x,
            res.lines[0].y,
            res.lines[0].width,
            res.lines[0].height
        ),
        (100, 50, 300, 25)
    );
    assert_eq!((res.lines[0].cx, res.lines[0].cy), (250, 62));
    assert_eq!(res.lines[1].text, "Bottom Button");
    assert_eq!(
        (
            res.lines[1].x,
            res.lines[1].y,
            res.lines[1].width,
            res.lines[1].height
        ),
        (500, 400, 200, 50)
    );
    assert_eq!(res.text, "Top Title\nBottom Button");
}

#[test]
fn parses_tesseract_tsv_and_groups_words_into_lines() {
    let tsv = "\
level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\twidth\theight\tconf\ttext
5\t1\t1\t1\t1\t1\t10\t20\t40\t16\t95\tSave
5\t1\t1\t1\t1\t2\t55\t20\t35\t16\t91\tFile
5\t1\t1\t1\t2\t1\t10\t60\t60\t16\t88\tCancel
";
    let res = parse_tesseract_tsv(tsv, 800, 600);
    assert_eq!(res.engine, "tesseract");
    assert_eq!(res.lines.len(), 2);
    assert_eq!(res.lines[0].text, "Save File");
    assert_eq!(
        (
            res.lines[0].x,
            res.lines[0].y,
            res.lines[0].width,
            res.lines[0].height
        ),
        (10, 20, 80, 16)
    );
    assert_eq!((res.lines[0].cx, res.lines[0].cy), (50, 28));
    assert_eq!(res.lines[1].text, "Cancel");
    assert_eq!(res.text, "Save File\nCancel");
}
