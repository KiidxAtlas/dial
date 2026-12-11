use super::*;
use serde_json::json;

const HEAD: &str = "c11db5092af77539de32a605aa747d49f7e5c654";
const OTHER_HEAD: &str = "aaaabbbbbccccdddddeeeeefffff000001111122";
const SECRET: &[u8] = b"local-test-shared-secret";

fn key(secret: &[u8]) -> hmac::Key {
    hmac::Key::new(hmac::HMAC_SHA256, secret)
}

fn payload() -> Value {
    json!({
        "action": "completed",
        "repository": {"full_name": "Example/Project"},
        "workflow_job": {
            "id": 2468,
            "run_id": 1357,
            "head_sha": HEAD,
            "workflow_name": "Checks",
            "name": "Build & test 🚀",
            "run_attempt": 2,
            "status": "completed",
            "conclusion": "failure",
            "steps": [
                {"number": 1, "name": "Checkout", "status": "completed", "conclusion": "success"},
                {"number": 2, "name": "Tests", "status": "completed", "conclusion": "failure"}
            ]
        }
    })
}

fn signature(key: &hmac::Key, body: &str) -> String {
    format!(
        "sha256={}",
        dial_core::hex(hmac::sign(key, body.as_bytes()).as_ref())
    )
}

fn request(line: &str, event: &str, signature: &str, extra: &str, body: &str) -> String {
    format!(
        "{line}\r\nHost: hooks.example.invalid\r\nContent-Length: {}\r\nX-Hub-Signature-256: {signature}\r\nX-GitHub-Event: {event}\r\n{extra}\r\n{body}",
        body.len()
    )
}

fn deliver(
    source: &Source,
    key: &hmac::Key,
    payload: &Value,
    extra: &str,
) -> HttpResult<&'static str> {
    // Whitespace and UTF-8 are part of the signed bytes, not canonicalized JSON.
    let body = serde_json::to_string_pretty(payload).unwrap();
    let message = request(
        "POST /github/webhook HTTP/1.1",
        "workflow_job",
        &signature(key, &body),
        extra,
        &body,
    );
    handle_request(message.as_bytes(), source, key)
}

#[test]
fn signed_job_reaches_matching_pins_once_even_if_delivery_id_changes() {
    let source = Arc::new(Source::new("example/project".into()));
    let key = key(SECRET);
    let mut head = source
        .subscribe("GitHub.COM/Example/PROJECT", Pin::Head(HEAD.to_uppercase()))
        .unwrap();
    let mut run = source.subscribe("example/project", Pin::Run(1357)).unwrap();
    let mut other_head = source
        .subscribe("example/project", Pin::Head(OTHER_HEAD.into()))
        .unwrap();
    let mut other_run = source.subscribe("example/project", Pin::Run(5000)).unwrap();
    for repo in ["enterprise.example/example/project", "example/other"] {
        assert!(source.subscribe(repo, Pin::Run(1357)).is_none(), "{repo}");
    }

    assert_eq!(
        deliver(&source, &key, &payload(), "X-GitHub-Delivery: first\r\n"),
        Ok(NO_CONTENT)
    );
    let [event]: [GithubJobFailure; 1] = head.drain().try_into().unwrap();
    assert_eq!(event.key.repo, "github.com/example/project");
    assert_eq!(event.key.head_sha, HEAD);
    assert_eq!(event.key.job_id, 2468);
    assert_eq!(event.key.run_attempt, Some(2));
    assert_eq!(event.job_name, "Build & test 🚀");
    assert_eq!(
        event.failed_step.as_ref().unwrap().name.as_deref(),
        Some("Tests")
    );
    assert_eq!(run.drain(), vec![event]);
    assert!(other_head.drain().is_empty());
    assert!(other_run.drain().is_empty());

    let mut late = source.subscribe("example/project", Pin::Run(1357)).unwrap();
    assert!(late.drain().is_empty());
    assert_eq!(
        deliver(&source, &key, &payload(), "X-GitHub-Delivery: replay\r\n"),
        Ok(NO_CONTENT)
    );
    assert!(head.drain().is_empty());
    assert!(run.drain().is_empty());
    assert!(late.drain().is_empty());
}

#[test]
fn invalid_auth_framing_and_route_do_not_publish() {
    let source = Arc::new(Source::new("example/project".into()));
    let trusted = key(SECRET);
    let mut cursor = source.subscribe("example/project", Pin::Run(1357)).unwrap();
    let body = payload().to_string();
    let sig = signature(&trusted, &body);
    let line = "POST /github/webhook HTTP/1.1";
    for (name, message, result) in [
        (
            "changed raw bytes",
            request(line, "workflow_job", &sig, "", &format!("{body}\n")),
            Err(FORBIDDEN),
        ),
        (
            "wrong secret",
            request(
                line,
                "workflow_job",
                &signature(&key(b"other"), &body),
                "",
                &body,
            ),
            Err(FORBIDDEN),
        ),
        (
            "wrong format",
            request(line, "workflow_job", "sha1=00", "", &body),
            Err(FORBIDDEN),
        ),
        (
            "duplicate signature",
            request(
                line,
                "workflow_job",
                &sig,
                &format!("x-hub-signature-256: {sig}\r\n"),
                &body,
            ),
            Err(BAD_REQUEST),
        ),
        (
            "duplicate content length",
            request(line, "workflow_job", &sig, "content-length: 0\r\n", &body),
            Err(BAD_REQUEST),
        ),
        (
            "ambiguous transfer",
            request(
                line,
                "workflow_job",
                &sig,
                "Transfer-Encoding: chunked\r\n",
                &body,
            ),
            Err(BAD_REQUEST),
        ),
        (
            "path has query",
            request(
                "POST /github/webhook?extra=1 HTTP/1.1",
                "workflow_job",
                &sig,
                "",
                &body,
            ),
            Err("404 Not Found"),
        ),
        (
            "wrong method",
            request(
                "GET /github/webhook HTTP/1.1",
                "workflow_job",
                &sig,
                "",
                &body,
            ),
            Err("405 Method Not Allowed"),
        ),
        (
            "body too large",
            request(line, "workflow_job", &sig, "", &"x".repeat(MAX_BODY + 1)),
            Err("413 Content Too Large"),
        ),
        (
            "headers too large",
            request(
                line,
                "workflow_job",
                &sig,
                &format!("X-Huge: {}\r\n", "x".repeat(MAX_HEADERS)),
                &body,
            ),
            Err(HEADERS_TOO_LARGE),
        ),
    ] {
        assert_eq!(
            handle_request(message.as_bytes(), &source, &trusted),
            result,
            "{name}"
        );
    }
    assert!(cursor.drain().is_empty());
}

#[test]
fn signed_json_not_headers_controls_scope_and_completion() {
    let source = Arc::new(Source::new("example/project".into()));
    let key = key(SECRET);
    let mut cursor = source.subscribe("example/project", Pin::Run(1357)).unwrap();
    for (pointer, value, result) in [
        (
            "/repository/full_name",
            json!("different/project"),
            Err(FORBIDDEN),
        ),
        (
            "/repository/full_name",
            json!("github.com/example/project"),
            Err(FORBIDDEN),
        ),
        ("/action", json!("in_progress"), Ok(NO_CONTENT)),
        ("/workflow_job/status", json!("in_progress"), Ok(NO_CONTENT)),
        ("/workflow_job/conclusion", json!("success"), Ok(NO_CONTENT)),
        (
            "/workflow_job/conclusion",
            json!("cancelled"),
            Ok(NO_CONTENT),
        ),
        ("/workflow_job/head_sha", json!("c11db5"), Ok(NO_CONTENT)),
    ] {
        let mut data = payload();
        *data.pointer_mut(pointer).unwrap() = value;
        assert_eq!(
            deliver(
                &source,
                &key,
                &data,
                "X-GitHub-Repository: example/project\r\n"
            ),
            result,
            "{pointer}"
        );
    }
    assert!(cursor.drain().is_empty());
}

#[test]
fn lagging_cursor_recovers_at_oldest_retained_delivery() {
    let source = Arc::new(Source::new("example/project".into()));
    let key = key(SECRET);
    let mut cursor = source.subscribe("example/project", Pin::Run(1357)).unwrap();
    for id in 1..=MAX_BACKLOG + 1 {
        let mut data = payload();
        data["workflow_job"]["id"] = json!(id);
        assert_eq!(deliver(&source, &key, &data, ""), Ok(NO_CONTENT));
    }
    assert_eq!(
        cursor
            .drain()
            .into_iter()
            .map(|event| event.key.job_id)
            .collect::<Vec<_>>(),
        (2..=MAX_BACKLOG as u64 + 1).collect::<Vec<_>>()
    );
    assert!(cursor.drain().is_empty());
}

#[test]
fn secret_file_is_private_bounded_and_read_without_newline() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("webhook-secret");
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&path).unwrap();
    file.write_all(SECRET).unwrap();
    file.write_all(b"\r\n").unwrap();
    drop(file);
    let signature = hmac::sign(&key(SECRET), b"example");
    assert!(hmac::verify(&load_key(&path).unwrap(), b"example", signature.as_ref()).is_ok());
    assert!(load_key(Path::new("relative-file")).is_err());
    assert!(load_key(dir.path()).is_err());
    #[cfg(unix)]
    {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let link = dir.path().join("link");
        symlink(&path, &link).unwrap();
        assert!(load_key(&link).is_err());
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(load_key(&path).is_err());
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    std::fs::write(&path, vec![b'x'; MAX_SECRET + 1]).unwrap();
    assert!(load_key(&path).is_err());
}
