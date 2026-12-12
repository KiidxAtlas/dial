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

#[test]
fn a_known_length_counts_when_it_costs_more_than_the_size() {
    // Ten minutes of video in 6 MB: 15,000 tokens by size, 180,000 by length.
    let long = json!({"kind":"video","bytes":6_000_000,"seconds":600.0});
    assert_eq!(estimate_tokens(&long), 180_000);
    // A short, high-bitrate clip keeps the size estimate; audio costs 32 tokens a second.
    assert_eq!(
        estimate_tokens(&json!({"kind":"video","bytes":4_000_000,"seconds":5.0})),
        10_000
    );
    assert_eq!(
        estimate_tokens(&json!({"kind":"audio","bytes":400_000,"seconds":3600.0})),
        115_200
    );
}

/// Builds `[size][kind][body]` boxes.
fn mp4_box(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut out = ((body.len() + 8) as u32).to_be_bytes().to_vec();
    out.extend_from_slice(kind);
    out.extend_from_slice(body);
    out
}

#[test]
fn mp4_length_comes_from_the_movie_header() {
    // Version 0: flags, two 4-byte times, timescale 1000, duration 22833.
    let mut v0 = vec![0u8; 12];
    v0.extend(1000u32.to_be_bytes());
    v0.extend(22_833u32.to_be_bytes());
    v0.extend([0u8; 80]);
    let file = [
        mp4_box(b"ftyp", b"isom\0\0\0\0"),
        mp4_box(b"moov", &mp4_box(b"mvhd", &v0)),
    ]
    .concat();
    assert_eq!(mp4_seconds(&file), Some(22.833));
    // Version 1: 8-byte times and duration; the moov after a large mdat is still found.
    let mut v1 = vec![1u8, 0, 0, 0];
    v1.extend([0u8; 16]);
    v1.extend(600u32.to_be_bytes());
    v1.extend(36_000u64.to_be_bytes());
    let file = [
        mp4_box(b"mdat", &[7u8; 5000]),
        mp4_box(b"moov", &mp4_box(b"mvhd", &v1)),
    ]
    .concat();
    assert_eq!(mp4_seconds(&file), Some(60.0));
    // Not MP4, cut short, or a zero timescale.
    assert_eq!(mp4_seconds(b"\x1aE\xdf\xa3matroska"), None);
    assert_eq!(mp4_seconds(&file[..file.len() - 4]), None);
    let mut zero = vec![0u8; 12];
    zero.extend([0u8; 8]);
    assert_eq!(
        mp4_seconds(&mp4_box(b"moov", &mp4_box(b"mvhd", &zero))),
        None
    );
}

#[test]
fn tool_media_follows_its_tool_results_in_one_user_message() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("clip"), b"RIFF0000WAVEdata").unwrap();
    let reference = json!({
        "root": dir.path(), "path": "clip", "kind": "audio", "mime": "audio/wav", "bytes": 16,
        "sha256": format!("{:x}", Sha256::digest(b"RIFF0000WAVEdata")),
        "label": "System audio replay audio",
    });
    let messages = vec![
        json!({"role":"user","content":"what was that sound?"}),
        json!({"role":"assistant","content":null,"tool_calls":[]}),
        json!({"role":"tool","tool_call_id":"a","content":"labels","dial_media":[reference]}),
        json!({"role":"tool","tool_call_id":"b","content":"other"}),
        json!({"role":"assistant","content":"done"}),
    ];
    let prepared = prepare(
        &chat(messages.clone()),
        MediaInput {
            audio: true,
            video: false,
        },
        &mut |_| {},
    )
    .unwrap();
    let roles: Vec<_> = prepared
        .messages
        .iter()
        .map(|m| m["role"].as_str().unwrap())
        .collect();
    assert_eq!(
        roles,
        ["user", "assistant", "tool", "tool", "user", "assistant"]
    );
    assert_eq!(
        prepared.messages[2]["content"], "labels",
        "tool text stays text"
    );
    assert!(prepared.messages[2].get("dial_media").is_none());
    let user = &prepared.messages[4];
    assert_eq!(user["dial_generated_user"], true);
    assert_eq!(
        user["content"][0]["text"],
        "[audio from the tool result above: \"System audio replay audio\"]"
    );
    assert_eq!(user["content"][1]["type"], "input_audio");

    // A model without audio input gets a note in place of the clip, still after the tool run.
    let prepared = prepare(&chat(messages), MediaInput::default(), &mut |_| {}).unwrap();
    assert_eq!(
        prepared.messages[4]["content"],
        "[Tool audio \"System audio replay audio\" not sent: this model does not take audio input]"
    );
}

#[test]
fn tool_images_and_audio_share_one_generated_user_message() {
    let png = STANDARD
        .decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aY4cAAAAASUVORK5CYII=")
        .unwrap();
    let image = crate::llm::images::inline_attachment(&png).unwrap();
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("clip"), b"RIFF0000WAVEdata").unwrap();
    let audio = json!({
        "root": dir.path(), "path": "clip", "kind": "audio", "mime": "audio/wav", "bytes": 16,
        "sha256": format!("{:x}", Sha256::digest(b"RIFF0000WAVEdata")), "label": "replay",
    });
    let req = chat(vec![
        json!({"role":"user","content":"what was that?"}),
        json!({"role":"assistant","content":null,"tool_calls":[]}),
        json!({"role":"tool","tool_call_id":"a","content":"sound view","dial_images":[image],"dial_media":[audio]}),
        json!({"role":"assistant","content":"a chime"}),
    ]);
    // The provider runs media first, then images, on the same request copy.
    let media = prepare(
        &req,
        MediaInput {
            audio: true,
            video: false,
        },
        &mut |_| {},
    )
    .unwrap();
    let prepared = crate::llm::images::prepare(
        &media,
        true,
        &crate::llm::images::NoticeTracker::default(),
        &mut |_| {},
    )
    .unwrap();
    let roles: Vec<_> = prepared
        .messages
        .iter()
        .map(|m| m["role"].as_str().unwrap())
        .collect();
    assert_eq!(roles, ["user", "assistant", "tool", "user", "assistant"]);
    let types: Vec<_> = prepared.messages[3]["content"]
        .as_array()
        .unwrap()
        .iter()
        .map(|part| part["type"].as_str().unwrap())
        .collect();
    assert!(
        types.contains(&"image_url") && types.contains(&"input_audio"),
        "{types:?}"
    );
}
