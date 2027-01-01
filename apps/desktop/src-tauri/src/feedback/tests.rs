use super::{FeedbackPayload, FeedbackSubmission, build_payload, post_feedback, resolve_endpoint};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::thread;

fn empty_submission() -> FeedbackSubmission {
    FeedbackSubmission {
        campaign: "v0.4.16".into(),
        sentiment: None,
        focus_areas: Vec::new(),
        improve: String::new(),
        working_well: None,
        contact: None,
    }
}

#[test]
fn build_payload_rejects_empty_and_overlong_inputs() {
    let err = build_payload(empty_submission()).expect_err("empty submission should fail");
    assert!(err.contains("Enter a note"), "unexpected error: {err}");

    let mut too_long = empty_submission();
    too_long.improve = "a".repeat(4_001);
    let err = build_payload(too_long).expect_err("overlong improve text should fail");
    assert!(err.contains("4000"), "unexpected error: {err}");

    let mut too_many_areas = empty_submission();
    too_many_areas.focus_areas = (0..13).map(|i| format!("area_{i}")).collect();
    let err = build_payload(too_many_areas).expect_err("too many focus areas should fail");
    assert!(err.contains("12"), "unexpected error: {err}");
}

#[test]
fn build_payload_trims_dedupes_and_populates_runtime_metadata() {
    let payload = build_payload(FeedbackSubmission {
        campaign: "  v0.4.16  ".into(),
        sentiment: Some("  pretty_good ".into()),
        focus_areas: vec![
            " speed_reliability ".into(),
            "".into(),
            "speed_reliability".into(),
            "ui_workflow".into(),
        ],
        improve: "  Faster startup on large repos  ".into(),
        working_well: Some("   ".into()),
        contact: Some("  @alex ".into()),
    })
    .expect("valid submission should build");

    assert_eq!(payload.campaign, "v0.4.16");
    assert_eq!(payload.sentiment.as_deref(), Some("pretty_good"));
    assert_eq!(
        payload.focus_areas,
        vec!["speed_reliability", "ui_workflow"]
    );
    assert_eq!(
        payload.improve.as_deref(),
        Some("Faster startup on large repos")
    );
    assert_eq!(payload.working_well, None);
    assert_eq!(payload.contact.as_deref(), Some("@alex"));
    assert_eq!(payload.app_version, env!("CARGO_PKG_VERSION"));
    assert_eq!(payload.os, std::env::consts::OS);
    assert_eq!(payload.arch, std::env::consts::ARCH);
}

#[test]
fn resolve_endpoint_uses_default_and_validates_override() {
    assert_eq!(
        resolve_endpoint(None).expect("default endpoint should resolve"),
        "https://dial.rootatlas.dev/api/feedback"
    );
    assert_eq!(
        resolve_endpoint(Some("  ")).expect("blank override should fall back"),
        "https://dial.rootatlas.dev/api/feedback"
    );
    assert_eq!(
        resolve_endpoint(Some(" http://127.0.0.1:8787/api/feedback "))
            .expect("http override should work for local dev"),
        "http://127.0.0.1:8787/api/feedback"
    );
    assert!(resolve_endpoint(Some("ftp://example.com/feedback")).is_err());
    assert!(resolve_endpoint(Some("https://example.com/bad url")).is_err());
}

fn spawn_mock_server(status_line: &'static str) -> (String, thread::JoinHandle<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback listener");
    let addr = listener.local_addr().expect("read local addr");
    let handle = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept request");
        let mut buf = [0u8; 8192];
        let mut raw = Vec::new();
        loop {
            let n = stream.read(&mut buf).expect("read request bytes");
            if n == 0 {
                break;
            }
            raw.extend_from_slice(&buf[..n]);
            if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                let header_text = String::from_utf8_lossy(&raw[..pos]);
                let content_len = header_text
                    .lines()
                    .find_map(|line| {
                        let (k, v) = line.split_once(':')?;
                        k.eq_ignore_ascii_case("content-length")
                            .then(|| v.trim().parse::<usize>().ok())
                            .flatten()
                    })
                    .unwrap_or(0);
                if raw.len() >= pos + 4 + content_len {
                    break;
                }
            }
        }
        let response = format!(
            "HTTP/1.1 {status_line}\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"
        );
        stream
            .write_all(response.as_bytes())
            .expect("write response");
        String::from_utf8_lossy(&raw).into_owned()
    });
    (format!("http://{addr}/api/feedback"), handle)
}

#[test]
fn post_feedback_sends_json_and_handles_http_status() {
    let mut sub = empty_submission();
    sub.improve = "Keep improving local models".into();
    let payload = build_payload(sub).expect("valid payload");

    let (url, server) = spawn_mock_server("200 OK");
    post_feedback(&url, &payload).expect("200 OK should succeed");
    let request = server.join().expect("server thread finished");
    assert!(request.starts_with("POST /api/feedback HTTP/1.1\r\n"));
    let body = request
        .split_once("\r\n\r\n")
        .map(|(_, b)| b)
        .expect("request has body");
    let decoded: FeedbackPayload = serde_json::from_str(body).expect("valid JSON body");
    assert_eq!(decoded, payload);

    let (err_url, err_server) = spawn_mock_server("503 Service Unavailable");
    let err = post_feedback(&err_url, &payload).expect_err("503 should fail");
    let _ = err_server.join();
    assert!(err.contains("503"), "unexpected error: {err}");
}
