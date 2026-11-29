use super::*;
use crate::llm::Chat;

fn chat(messages: Vec<Value>) -> Chat {
    Chat {
        messages,
        tools: Vec::new(),
        temperature: 0.0,
        max_tokens: 0,
        seed: None,
    }
}

#[test]
fn types_come_from_the_extension() {
    assert_eq!(
        media_type(Path::new("a/Clip.MP4")),
        Some((MediaKind::Video, "video/mp4"))
    );
    assert_eq!(
        media_type(Path::new("memo.m4a")),
        Some((MediaKind::Audio, "audio/mp4"))
    );
    assert_eq!(media_type(Path::new("notes.md")), None);
}

#[test]
fn accepted_media_is_inlined_and_the_rest_becomes_a_note() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("clip.mp4"), b"not really a video").unwrap();
    fs::write(dir.path().join("memo.wav"), b"RIFF....WAVE").unwrap();
    let video = attachment(dir.path(), Path::new("clip.mp4")).unwrap();
    let audio = attachment(dir.path(), Path::new("memo.wav")).unwrap();
    assert_eq!(video["kind"], "video");
    let message = json!({"role":"user","content":"What happens?","dial_media":[video, audio]});
    let req = chat(vec![message]);
    let mut notices = Vec::new();
    let only_video = MediaInput {
        audio: false,
        video: true,
    };
    let out = prepare(&req, only_video, &mut |n| notices.push(n.to_owned())).unwrap();
    let parts = out.messages[0]["content"].as_array().unwrap();
    assert!(out.messages[0].get("dial_media").is_none());
    assert_eq!(parts[0]["text"], "What happens?");
    let url = parts[2]["video_url"]["url"].as_str().unwrap();
    assert!(url.starts_with("data:video/mp4;base64,"));
    assert_eq!(
        inline_data(&parts[2]).unwrap(),
        (
            "video/mp4".to_owned(),
            STANDARD.encode(b"not really a video").as_str()
        )
    );
    assert!(
        parts[3]["text"]
            .as_str()
            .unwrap()
            .contains("not sent: this model does not take audio input")
    );
    assert!(notices.is_empty());
    // Audio maps to its own inline type.
    let both = prepare(
        &req,
        MediaInput {
            audio: true,
            video: true,
        },
        &mut |_| {},
    )
    .unwrap();
    let audio_part = &both.messages[0]["content"][4];
    assert_eq!(audio_part["input_audio"]["format"], "wav");
    assert_eq!(inline_data(audio_part).unwrap().0, "audio/wav");
}

#[test]
fn a_changed_file_is_not_sent() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("clip.webm"), b"first").unwrap();
    let video = attachment(dir.path(), Path::new("clip.webm")).unwrap();
    fs::write(dir.path().join("clip.webm"), b"second").unwrap();
    let req = chat(vec![
        json!({"role":"user","content":"","dial_media":[video]}),
    ]);
    let mut notices = Vec::new();
    let out = prepare(
        &req,
        MediaInput {
            audio: true,
            video: true,
        },
        &mut |n| notices.push(n.to_owned()),
    )
    .unwrap();
    assert!(
        out.messages[0]["content"]
            .as_str()
            .unwrap()
            .contains("unavailable: file changed")
    );
    assert_eq!(notices.len(), 1);
}

#[test]
fn references_stay_inside_the_project_and_count_toward_the_budget() {
    let dir = tempfile::tempdir().unwrap();
    assert!(attachment(dir.path(), Path::new("../x.mp4")).is_err());
    let message = json!({"dial_media":[{"bytes":4_000_000},{"bytes":10}]});
    assert_eq!(message_tokens(&message), 10_000 + 256);
    assert!(
        prepare(
            &chat(vec![json!({"role":"user","content":"hi"})]),
            MediaInput::default(),
            &mut |_| {}
        )
        .is_none()
    );
}
