use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::json;
use std::{fs, path::Path};

#[test]
fn companion_uses_only_explicit_unchanged_turn_attachments() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aY4cAAAAASUVORK5CYII=";
    let bytes = STANDARD.decode(png).unwrap();
    fs::write(root.join("screen.png"), &bytes).unwrap();
    fs::write(root.join("voice.wav"), b"sample").unwrap();
    let mut message = json!({
        "dial_images": [images::attachment(root, Path::new("screen.png")).unwrap()],
        "dial_media": [media::attachment(root, Path::new("voice.wav")).unwrap()]
    });
    let url = format!("data:image/png;base64,{png}");
    let wav = "data:audio/wav;base64,c2FtcGxl";
    assert_eq!(attachments(&message), (None, Some(wav.into())));
    message["dial_images"][0]["show_path"] = json!(true);
    assert_eq!(attachments(&message), (Some(url.clone()), Some(wav.into())));
    fs::write(root.join("voice.wav"), b"changed").unwrap();
    fs::remove_file(root.join("screen.png")).unwrap();
    assert_eq!(attachments(&message), (None, None));
    message["dial_images"][0] = images::inline_attachment(&bytes).unwrap();
    assert_eq!(attachments(&message), (Some(url), None));
}
