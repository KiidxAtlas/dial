//! A self-contained chat demo, isolated from the app origin and with no IPC bridge.
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use tauri::http::{Method, Request, Response};

pub(super) const SCHEME: &str = "dialdemo";
const POLICY: &str = include_str!("../../../src/demo.csp");
// A 12,000-code-unit card can require up to 36,000 UTF-8 bytes, plus Demo.vue's error reporter.
const MAX_HTML: usize = 37_000;

pub(super) fn page(request: &Request<Vec<u8>>) -> Response<Vec<u8>> {
    let html = request
        .uri()
        .query()
        .filter(|query| {
            request.method() == Method::GET
                && request.uri().path() == "/preview"
                && !query.is_empty()
                && query.len() <= MAX_HTML.div_ceil(3) * 4
        })
        .and_then(|query| URL_SAFE_NO_PAD.decode(query).ok())
        .and_then(|bytes| String::from_utf8(bytes).ok());
    let (status, body) = match html {
        Some(html) => (200, html.into_bytes()),
        None => (404, b"Demo unavailable".to_vec()),
    };
    Response::builder()
        .status(status)
        .header("Content-Type", "text/html; charset=utf-8")
        .header(
            "Content-Security-Policy",
            format!("{}; sandbox allow-scripts", POLICY.trim()),
        )
        .header("Referrer-Policy", "no-referrer")
        .header("X-Content-Type-Options", "nosniff")
        .header("Cache-Control", "no-store")
        .body(body)
        .expect("constant demo response headers")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn demo_response_is_bounded_and_sandboxed_without_a_runtime() {
        let html = "<script>document.body.textContent='Olá';</script>";
        let uri = format!(
            "dialdemo://localhost/preview?{}",
            URL_SAFE_NO_PAD.encode(html)
        );
        let response = page(&Request::get(uri).body(vec![]).unwrap());
        assert_eq!(response.status(), 200);
        assert_eq!(response.body(), html.as_bytes());
        let csp = response.headers()["Content-Security-Policy"]
            .to_str()
            .unwrap();
        assert!(csp.contains("sandbox allow-scripts"));
        assert!(!csp.contains("allow-same-origin"));
        assert!(csp.contains("connect-src 'none'"));
        for uri in [
            "/preview",
            "/preview?%%",
            "/wrong?YQ",
            &format!("/preview?{}", "A".repeat(MAX_HTML.div_ceil(3) * 4 + 1)),
        ] {
            assert_eq!(page(&Request::get(uri).body(vec![]).unwrap()).status(), 404);
        }
    }
}
