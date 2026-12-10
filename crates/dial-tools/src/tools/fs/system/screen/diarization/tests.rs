use super::*;
use serde_json::json;

#[test]
fn turns_are_ordered_anonymized_and_overlap_is_preserved() {
    let bytes = br#"{"version":1,"turns":[
        {"start_ms":20,"end_ms":30,"speaker":90},
        {"start_ms":5,"end_ms":15,"speaker":0},
        {"start_ms":0,"end_ms":10,"speaker":90}
    ]}"#;
    let turns = parse_response(bytes, 30).unwrap();
    assert_eq!(
        turns
            .iter()
            .map(|turn| (turn.start_ms, turn.end_ms, turn.speaker))
            .collect::<Vec<_>>(),
        [(0, 10, 1), (5, 15, 2), (20, 30, 1)]
    );
    assert!(
        parse_response(br#"{"version":1,"turns":[]}"#, 30)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn invalid_or_unbounded_response_is_rejected_whole() {
    for (turn, expected) in [
        (json!({"start_ms": 2,"end_ms": 2,"speaker": 4}), "timestamp"),
        (json!({"start_ms": 3,"end_ms": 2,"speaker": 4}), "timestamp"),
        (json!({"start_ms": 0,"end_ms": 4,"speaker": 4}), "timestamp"),
        (
            json!({"start_ms": 0,"end_ms": 1,"speaker": "Alice"}),
            "schema",
        ),
        (json!({"start_ms": 0,"end_ms": 1,"speaker": -1}), "schema"),
        (json!({"start_ms": 0.1,"end_ms": 1,"speaker": 4}), "schema"),
        (
            json!({"start_ms": 0,"end_ms": 1,"speaker": 4,"name": "Alice"}),
            "schema",
        ),
    ] {
        let valid = json!({"start_ms": 0,"end_ms": 1,"speaker": 4});
        let response = json!({"version": 1,"turns": [valid, turn]});
        let error = parse_response(response.to_string().as_bytes(), 3).unwrap_err();
        assert!(error.contains(expected), "{response}: {error}");
    }
    for bytes in [
        br#"{"version":2,"turns":[]}"#.as_slice(),
        br#"{"version":1,"version":1,"turns":[]}"#,
        br#"{"version":1,"turns":[]} log line"#,
    ] {
        assert!(parse_response(bytes, 3).is_err());
    }
    let response = json!({"version": 1,"turns": vec![
        json!({"start_ms": 0,"end_ms": 1,"speaker": 4}); MAX_TURNS + 1
    ]});
    let error = parse_response(response.to_string().as_bytes(), 3).unwrap_err();
    assert!(error.contains("request a shorter replay window"), "{error}");
}

#[cfg(unix)]
#[test]
fn only_the_authorized_wrapper_receives_exact_pcm_and_only_valid_output_is_used() {
    use crate::config::types::Config;
    use crate::tools::testkit;
    use std::{fs, os::unix::fs::PermissionsExt};

    let (dir, workspace) = testkit::workspace();
    let program = dir.path().join("test diarizer");
    let observed = dir.path().join("test diarizer.input");
    let make_wrapper = |body| {
        fs::write(
            &program,
            format!("#!/bin/sh\ncat > \"$0.input\" || exit 8\n{body}\n"),
        )
        .unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
    };
    make_wrapper(
        "printf '%s' '{\"version\":1,\"turns\":[{\"start_ms\":0,\"end_ms\":1,\"speaker\":47}]}'",
    );
    let config = Config::default();
    let no = |_: &str| false;
    let yes = |_: &str| true;
    let allow = |tool: &str, paths: &[std::path::PathBuf], unbounded: bool| {
        assert_eq!(tool, "read");
        assert!(paths.is_empty() && unbounded);
        Ok(())
    };
    let mut ctx = ToolContext {
        workspace: &workspace,
        config: &config,
        confirm: Some(&no),
        mutation_authorizer: Some(&allow),
    };
    let mut samples = [0i16; 17];
    samples[0] = i16::MIN;
    samples[1] = i16::MAX;
    let cancel = AtomicBool::new(false);
    let invoke =
        |ctx: &ToolContext<'_>| diarize(ctx, &program, &samples, &cancel, Duration::from_secs(5));
    assert!(invoke(&ctx).unwrap_err().contains("confirmation"));
    ctx.confirm = Some(&yes);
    ctx.mutation_authorizer = None;
    assert!(invoke(&ctx).unwrap_err().contains("authorization"));
    assert!(!observed.exists());

    ctx.mutation_authorizer = Some(&allow);
    let turns = invoke(&ctx).unwrap();
    assert_eq!(
        turns,
        [SpeakerTurn {
            start_ms: 0,
            end_ms: 1,
            speaker: 1
        }]
    );
    let received = fs::read(&observed).unwrap();
    assert_eq!(received.len(), 44 + 34);
    assert_eq!(&received[..4], b"RIFF");
    assert_eq!(&received[8..12], b"WAVE");
    assert_eq!(&received[20..28], &[1, 0, 1, 0, 0x80, 0x3e, 0, 0]); // PCM, mono, 16 kHz
    assert_eq!(&received[34..36], &[16, 0]);
    assert_eq!(&received[44..48], &[0, 0x80, 0xff, 0x7f]);

    // Do not display the wrapper's logs or accept valid-looking stdout when it fails.
    make_wrapper("printf '%s' '{\"version\":1,\"turns\":[]}'; echo PRIVATE >&2; exit 8");
    let error = invoke(&ctx).unwrap_err();
    assert!(
        error.contains("exit code 8") && !error.contains("PRIVATE"),
        "{error}"
    );

    make_wrapper("printf '%s' '{\"version\":1,\"turns\":[]}'; printf '%65536s' ''");
    assert!(invoke(&ctx).unwrap_err().contains("output exceeds"));
}
