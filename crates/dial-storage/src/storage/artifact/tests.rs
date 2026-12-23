use super::*;
use sha2::{Digest, Sha256};
#[test]
fn missing_artifacts_are_explicit_in_both_paging_modes() {
    let dir = tempfile::tempdir().unwrap();
    let store = ArtifactStore::new(dir.path()).unwrap();
    let uri = format!("artifact://{}", "a".repeat(64));
    for error in [
        store.retrieve(&uri, 1, 1).unwrap_err(),
        store.retrieve_bytes(&uri, 0, 1).unwrap_err(),
    ] {
        assert!(
            error
                .to_string()
                .contains("unavailable in this project's retained store")
        );
        assert!(error.to_string().contains(&uri));
        assert!(!error.to_string().contains(dir.path().to_str().unwrap()));
    }
}

#[test]
fn oversized_tool_png_becomes_a_decodable_model_preview() {
    use base64::Engine;
    use image::{ImageEncoder, codecs::png::PngEncoder};

    let dir = tempfile::tempdir().unwrap();
    let store = ArtifactStore::new(dir.path()).unwrap();
    // A deterministic noisy screenshot exercises the encoded-byte limit, not just dimensions.
    let (width, height) = (1600, 1200);
    let mut seed = 0x1234_5678u32;
    let pixels: Vec<u8> = (0..width * height * 3)
        .map(|_| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 24) as u8
        })
        .collect();
    let mut png = Vec::new();
    PngEncoder::new(&mut png)
        .write_image(&pixels, width, height, image::ExtendedColorType::Rgb8)
        .unwrap();
    let max = crate::llm::images::MAX_IMAGE_BYTES as usize;
    assert!(png.len() > max, "fixture must exceed the model cap");
    let mut output = ToolOutput::structured(json!({
        "width": width, "height": height,
        "artifact": {"media_type":"image/png", "encoding":"base64", "data":base64::engine::general_purpose::STANDARD.encode(&png)}
    }));
    let reference = capture_image(Some(&store), &mut output).unwrap().unwrap();
    let (bytes, mime) = crate::llm::images::verified_bytes(&reference).unwrap();
    assert!(bytes.len() <= max);
    assert!(image::load_from_memory(&bytes).is_ok());
    let data = output.data.unwrap();
    assert_eq!(data["artifact"]["preview"], true);
    assert_eq!(data["artifact"]["uri"], reference["uri"]);
    assert_eq!(data["artifact"]["bytes"], bytes.len());
    assert_eq!(data["artifact"]["media_type"], mime);
    assert_eq!(data["width"], width);
    assert_eq!(data["height"], height);
    assert!(data["artifact"].get("data").is_none());
}

#[test]
fn ranged_and_immutable() {
    let dir = tempfile::tempdir().unwrap();
    let store = ArtifactStore::new(dir.path()).unwrap();
    let uri = store.retain("a\nb\nc\n").unwrap();
    assert_eq!(uri, store.retain("a\nb\nc\n").unwrap());
    assert!(store.retrieve(&uri, 2, 1).unwrap().contains("2:b\n"));
    assert!(store.retrieve("artifact://../x", 1, 1).is_err());
}

#[test]
fn tail_uses_the_end_and_preserves_line_numbers() {
    let dir = tempfile::tempdir().unwrap();
    let store = ArtifactStore::new(dir.path()).unwrap();
    for content in ["first\nmiddle\nlast\n", "first\nmiddle\nlast"] {
        let uri = store.retain(content).unwrap();
        assert_eq!(
            store.retrieve_tail(&uri, 2).unwrap(),
            store.retrieve(&uri, 2, 2).unwrap()
        );
        assert_eq!(
            store.retrieve_tail(&uri, 20).unwrap(),
            store.retrieve(&uri, 1, 3).unwrap()
        );
        assert!(store.retrieve_tail(&uri, 0).is_err());
    }
}

#[test]
fn byte_pages_have_no_store_cap_and_stop_at_the_end() {
    let dir = tempfile::tempdir().unwrap();
    let store = ArtifactStore::new(dir.path()).unwrap();
    let bytes: Vec<u8> = (0..40_000u32).map(|n| (n % 251) as u8).collect();
    let uri = store.retain_exact_bytes(&bytes).unwrap();
    let page: serde_json::Value =
        serde_json::from_str(&store.retrieve_bytes(&uri, 0, usize::MAX).unwrap()).unwrap();
    use base64::Engine;
    let data = base64::engine::general_purpose::STANDARD
        .decode(page["data"].as_str().unwrap())
        .unwrap();
    assert_eq!(data, bytes);
    assert_eq!(page["next_offset"], 40_000);
    assert!(store.retrieve_bytes(&uri, 0, 0).is_err());
}
fn capped(max: u64, head: u64) -> (tempfile::TempDir, ArtifactStore) {
    let dir = tempfile::tempdir().unwrap();
    let store = ArtifactStore::new(dir.path())
        .unwrap()
        .with_limits(&ArtifactConfig {
            max_bytes: max,
            head_bytes: head,
        });
    (dir, store)
}

#[test]
fn capped_spool_keeps_head_marker_and_tail_and_hashes_stored_bytes() {
    let (_dir, store) = capped(64, 16);
    let mut spool = store.spool().unwrap();
    let stream: Vec<u8> = (0..1000u32).map(|n| b'a' + (n % 26) as u8).collect();
    for chunk in stream.chunks(7) {
        spool.write_all(chunk).unwrap();
    }
    assert_eq!(spool.elided_bytes(), 1000 - 64);
    let tail_path = spool.path.with_extension("tail");
    assert!(tail_path.exists());
    let uri = spool.finish().unwrap();
    assert!(!tail_path.exists(), "the tail ring is private scratch");
    let stored = fs::read(store.path(&uri).unwrap()).unwrap();
    assert!(stored.starts_with(&stream[..16]));
    assert!(stored.ends_with(&stream[1000 - 48..]));
    let text = String::from_utf8_lossy(&stored);
    assert!(
        text.contains(
            "[ARTIFACT TRUNCATED: kept first 16 B + last 48 B of 1000 B; 936 B elided from the middle]"
        ),
        "{text}"
    );
    let expected: String = Sha256::digest(&stored)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    assert_eq!(uri, format!("artifact://{expected}"));
}

#[test]
fn output_within_the_cap_stays_verbatim_even_past_the_head() {
    let (_dir, store) = capped(64, 16);
    let mut spool = store.spool().unwrap();
    let stream: Vec<u8> = (0..60u8).collect();
    spool.write_all(&stream).unwrap();
    assert_eq!(spool.elided_bytes(), 0);
    let uri = spool.finish().unwrap();
    assert_eq!(fs::read(store.path(&uri).unwrap()).unwrap(), stream);
}

#[test]
fn unbounded_and_head_only_limits() {
    let (_dir, store) = capped(0, 0);
    let mut spool = store.spool().unwrap();
    spool.write_all(&[7u8; 5000]).unwrap();
    let uri = spool.finish().unwrap();
    assert_eq!(fs::read(store.path(&uri).unwrap()).unwrap().len(), 5000);
    let (_dir, store) = capped(10, 10);
    let mut spool = store.spool().unwrap();
    spool.write_all(b"0123456789abcdef").unwrap();
    let uri = spool.finish().unwrap();
    let stored = String::from_utf8(fs::read(store.path(&uri).unwrap()).unwrap()).unwrap();
    assert!(
        stored.starts_with(
            "0123456789\n[ARTIFACT TRUNCATED: kept first 10 B + last 0 B of 16 B; 6 B elided"
        ),
        "{stored}"
    );
}

#[test]
fn abandoned_spool_is_removed() {
    let dir = tempfile::tempdir().unwrap();
    let store = ArtifactStore::new(dir.path()).unwrap();
    let spool = store.spool().unwrap();
    let path = spool.path.clone();
    drop(spool);
    assert!(!path.exists());
}

#[test]
fn finalized_integrity_counts_payload_not_truncation_marker() {
    use crate::runtime::execution::Completeness;
    let dir = tempfile::tempdir().unwrap();
    let store = ArtifactStore::new(dir.path())
        .unwrap()
        .with_limits(&ArtifactConfig {
            max_bytes: 8,
            head_bytes: 3,
        });
    let (uri, facts) = store.retain_with_integrity("0123456789abcdef").unwrap();
    assert_eq!(facts.retention, Completeness::Partial);
    assert_eq!(facts.capture, Completeness::Unknown);
    assert_eq!(facts.original_bytes, Some(16));
    assert_eq!(facts.retained_bytes, Some(8));
    assert_eq!(facts.omitted_bytes, Some(8));
    assert_eq!(facts.artifact.as_deref(), Some(uri.as_str()));
    assert!(
        store
            .retrieve(&uri, 1, 100)
            .unwrap()
            .contains("ARTIFACT TRUNCATED")
    );
}

#[test]
fn tool_audio_is_retained_as_media_and_bad_clips_are_dropped() {
    use base64::Engine;
    let dir = tempfile::tempdir().unwrap();
    let store = ArtifactStore::new(dir.path()).unwrap();
    let mut wav = b"RIFF\0\0\0\0WAVEfmt ".to_vec();
    wav.resize(64, 1);
    let encode = |bytes: &[u8]| base64::engine::general_purpose::STANDARD.encode(bytes);
    let mut output = ToolOutput::structured(json!({
        "audio": [
            {"label":"System audio replay audio","media_type":"audio/wav","encoding":"base64","data":encode(&wav),"seconds":2.5},
            {"label":"fake","media_type":"audio/wav","encoding":"base64","data":encode(b"not a wav file at all, just text padding......")},
        ]
    }));
    output.text = "replay sound".into();
    let media = capture_audio(Some(&store), &mut output);
    assert_eq!(media.len(), 1);
    let reference = &media[0];
    assert_eq!(reference["kind"], "audio");
    assert_eq!(reference["mime"], "audio/wav");
    assert_eq!(reference["label"], "System audio replay audio");
    assert_eq!(reference["seconds"], 2.5);
    assert_eq!(crate::llm::media::verified_bytes(reference).unwrap(), wav);
    let data = output.data.unwrap();
    assert!(data["audio"][0]["data"].is_null() && data["audio"][0]["uri"].is_string());
    assert!(data["audio"][1]["data"].is_null() && data["audio"][1]["unavailable"].is_string());
    assert!(
        output
            .text
            .contains("[Attached audio not kept: fake: audio data is not a WAV file]")
    );
    // Nothing to capture leaves the output alone.
    let mut plain = ToolOutput::ok("text".into());
    assert!(capture_audio(Some(&store), &mut plain).is_empty());
    assert_eq!(plain.text, "text");
}

#[test]
fn retained_artifact_maps_cleanly_to_canonical_artifact_meta() {
    use crate::runtime::artifact::{ArtifactOrigin, ArtifactVersion, PrivacyClass};
    let dir = tempfile::tempdir().unwrap();
    let store = ArtifactStore::new(dir.path()).unwrap();
    let content = b"structured tool output payload";
    let uri = store.retain_exact_bytes(content).unwrap();
    let digest = uri.strip_prefix("artifact://").unwrap().to_owned();

    let meta = store
        .meta(
            &uri,
            "application/octet-stream",
            ArtifactOrigin::ToolOutput,
            PrivacyClass::SessionPrivate,
        )
        .unwrap();
    assert_eq!(meta.id.as_str(), digest);
    assert_eq!(meta.size, content.len() as u64);
    assert_eq!(meta.uri(), uri);
    assert_eq!(meta.origin, ArtifactOrigin::ToolOutput);
    assert_eq!(meta.privacy, PrivacyClass::SessionPrivate);
    assert_eq!(meta.version, ArtifactVersion::Sha256 { digest });

    // Bare-digest rejection and missing/invalid URI handling fail closed.
    assert!(
        store
            .meta(
                "artifact://not-a-digest",
                "text/plain",
                ArtifactOrigin::ToolOutput,
                PrivacyClass::SessionPrivate,
            )
            .is_err()
    );
    assert!(
        store
            .meta(
                &format!("artifact://{}", "0".repeat(64)),
                "text/plain",
                ArtifactOrigin::ToolOutput,
                PrivacyClass::SessionPrivate,
            )
            .is_err()
    );
    assert!(
        store
            .meta(
                &uri,
                "   ",
                ArtifactOrigin::ToolOutput,
                PrivacyClass::SessionPrivate,
            )
            .is_err()
    );
}
