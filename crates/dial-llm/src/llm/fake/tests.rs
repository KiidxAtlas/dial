use super::*;
use crate::llm::{catalog, local_server};
use serde_json::json;

/// Tests bind port 0, so a later test can get the port an earlier one used. The process-wide
/// server caches must not answer for the new server, or the probe its scripts expect never comes
/// and every later script is served to the wrong request.
#[test]
fn a_server_on_a_reused_port_is_probed_afresh() {
    let llama = json!({"total_slots":4,"default_generation_settings":{"n_ctx":4096}});
    let first = serve(vec![super::json(200, &llama)]);
    let base = format!("{}/v1", first.url);
    let facts = local_server::facts("llama-cpp", "m", Some(&base), None, &[]);
    assert_eq!(facts.slots, Some(4));
    assert!(catalog::is_llama_server(&base, None, &[]), "cached");
    assert_eq!(first.requests().len(), 1);

    let address = first.url.trim_start_matches("http://");
    let listener = TcpListener::bind(address).expect("rebind the released port");
    let not_found = || super::json(404, &json!({}));
    let second = serve_on(listener, vec![not_found()]);
    assert_eq!(second.url, first.url);
    assert_eq!(
        local_server::facts("llama-cpp", "m", Some(&base), None, &[]).slots,
        None
    );
    assert!(!catalog::is_llama_server(&base, None, &[]));
    assert_eq!(
        second.requests().len(),
        1,
        "the new server was asked, and its /props 404 answered the second lookup"
    );
}

#[test]
fn origins_match_on_a_port_boundary_only() {
    let origin = "http://127.0.0.1:5000";
    assert!(crate::llm::same_origin("http://127.0.0.1:5000", origin));
    assert!(crate::llm::same_origin("http://127.0.0.1:5000/v1", origin));
    assert!(!crate::llm::same_origin(
        "http://127.0.0.1:50001/v1",
        origin
    ));
    assert!(!crate::llm::same_origin("http://127.0.0.2:5000/v1", origin));
}

/// A client that stops before using every script must fail the test that waits on the server,
/// not block it forever in `accept`.
#[test]
fn requests_give_up_when_scripted_connections_stop_arriving() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let fake = serve_with_idle(
        listener,
        vec![super::json(200, &json!({})), super::json(200, &json!({}))],
        Duration::from_millis(200),
    );
    let response = ureq::get(&format!("{}/one", fake.url)).call().unwrap();
    assert_eq!(response.status(), 200);
    let started = Instant::now();
    let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| fake.requests()))
        .expect_err("one of two scripts was never requested");
    assert!(started.elapsed() < Duration::from_secs(10));
    let message = panic.downcast_ref::<String>().cloned().unwrap_or_default();
    assert!(
        message.contains("1 of 2 scripted connections arrived"),
        "{message}"
    );
}

/// A scripted silence lasts its full length for a connected client and ends when the client hangs up.
#[test]
fn scripted_silence_ends_early_only_when_the_client_hangs_up() {
    let connect = |fake: &Fake| {
        let mut client =
            std::net::TcpStream::connect(fake.url.trim_start_matches("http://")).unwrap();
        client.write_all(b"GET / HTTP/1.1\r\n\r\n").unwrap();
        let mut head = vec![0u8; SSE_HEAD.len()];
        client.read_exact(&mut head).unwrap();
        client
    };
    let silence = Duration::from_millis(400);
    let fake = serve(vec![Script::Stall { silence }]);
    let started = Instant::now();
    let mut client = connect(&fake);
    assert_eq!(client.read(&mut [0u8; 1]).unwrap(), 0);
    assert!(started.elapsed() >= silence, "{:?}", started.elapsed());

    let fake = serve(vec![Script::Stall {
        silence: Duration::from_secs(60),
    }]);
    drop(connect(&fake));
    let started = Instant::now();
    assert_eq!(fake.requests().len(), 1);
    assert!(started.elapsed() < Duration::from_secs(10));
}

#[test]
fn optional_capability_probes_do_not_consume_chat_replies() {
    for probes in [false, true] {
        let server = serve_chat_with_optional_probes(vec![
            super::json(200, &json!({"turn": 1})),
            super::json(200, &json!({"turn": 2})),
        ]);
        let client: ureq::Agent = ureq::Agent::config_builder()
            .proxy(None)
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(5)))
            .build()
            .into();
        for (turn, paths) in [
            (1, ["/props", "/api/v0/models/test"]),
            (2, ["/api/v1/models", "/api/ps"]),
        ] {
            for probe in paths.into_iter().filter(|_| probes) {
                let response = client
                    .get(&format!("{}{probe}", server.url))
                    .call()
                    .unwrap();
                assert_eq!(response.status(), 404);
            }
            if probes && turn == 1 {
                let response = client
                    .post(&format!("{}/api/show", server.url))
                    .send("{}")
                    .unwrap();
                assert_eq!(response.status(), 404);
            }
            let mut response = client
                .post(&format!("{}/v1/chat/completions", server.url))
                .send("{}")
                .unwrap();
            let reply: serde_json::Value = response.body_mut().read_json().unwrap();
            assert_eq!(reply, json!({"turn":turn}));
        }
        assert_eq!(server.requests().len(), if probes { 7 } else { 2 });
    }
}
