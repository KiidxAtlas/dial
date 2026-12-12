use super::*;
use crate::agent::run::tool_exposure::default_offer_tests::with_default_agent;

#[test]
fn omni_retrieval_is_opt_in_nonhermetic_and_typed() {
    let service = llm::fake::serve(
        ["focused", "none", "unlisted prose"]
            .map(|choice| llm::fake::json(200, &json!({"answers":{"choice":{"choice":choice}}})))
            .into(),
    );
    let overlay = format!(
        "[model_roles.decision]\nprovider='omni'\nmodel='d1-omni-2b'\nbase_url='{}'\n[laya]\nenabled=false",
        service.url
    );
    with_default_agent(&overlay, |agent| {
        #[derive(Default)]
        struct Transcript(Vec<String>);
        impl Ui for Transcript {
            fn notice(&mut self, text: &str) {
                self.0.push(text.into());
            }
        }
        let mut ui = Transcript::default();
        let mut advice = |agent: &Agent<'_>| {
            let mut message = json!({});
            let before = ui.0.len();
            let hint = agent.retrieval_advice("Fix parser.rs", &mut message, &mut ui);
            assert_eq!(
                message["dial_omni"].as_str(),
                ui.0.get(before).and_then(|s| s.strip_prefix("Omni · "))
            );
            hint
        };
        agent.hermetic = true;
        assert!(advice(agent).is_none());
        agent.hermetic = false;
        agent.interrupt.store(true, Ordering::SeqCst);
        assert!(advice(agent).is_none());
        agent.interrupt.store(false, Ordering::SeqCst);
        // Only the first scripted answer produces a hint. Neither skip above may consume it.
        // Fake::requests joins the server, so inspect requests only after all three calls.
        assert!(advice(agent).is_some());
        assert!(advice(agent).is_none());
        assert!(advice(agent).is_none());
        assert_eq!(
            ui.0,
            [
                "Omni · Online · Retrieval: focused search",
                "Omni · Online · Retrieval: no extra context suggested",
                "Omni · Retrieval: unavailable · check the configured server with `dial omni check`"
            ]
        );
    });
    assert_eq!(service.requests().len(), 3);
}

#[test]
#[ignore = "requires installed Omni weights, llama-server and free loopback port 8080"]
fn omni_cold_turn_starts_reuses_and_releases_server() {
    use std::net::TcpListener;
    let addr = "127.0.0.1:8080";
    drop(TcpListener::bind(addr).unwrap());
    with_default_agent(
        "[model_roles.decision]\nprovider='omni'\nmodel='d1-omni-2b'",
        |agent| {
            agent.hermetic = false;
            let home = crate::config::paths::user_dir().unwrap();
            let src = crate::config::paths::models_dir(&home).join("d1-omni-2b");
            let dst = crate::config::paths::models_dir(&agent.config.user_dir).join("d1-omni-2b");
            if src.is_dir() && src != dst {
                std::fs::create_dir_all(&dst).unwrap();
                for name in ["d1-Omni-2B-Q8_0.gguf", "mmproj-d1-Omni-2B-Q8_0.gguf"] {
                    std::fs::hard_link(src.join(name), dst.join(name)).unwrap();
                }
            }
            struct Transcript(Vec<String>);
            impl Ui for Transcript {
                fn diagnostic(&mut self, message: &str) {
                    eprintln!("{message}");
                }
                fn notice(&mut self, text: &str) {
                    self.0.push(text.into());
                }
            }
            let mut ui = Transcript(vec![]);
            for _ in 0..2 {
                let mut message = json!({});
                agent.retrieval_advice(
                    "Read src/config.rs and tell me the default timeout.",
                    &mut message,
                    &mut ui,
                );
                assert_eq!(message["dial_omni"], "Online · Retrieval: focused search");
                assert_eq!(
                    ui.0.last().unwrap(),
                    "Omni · Online · Retrieval: focused search"
                );
            }
        },
    );
    assert!(std::net::TcpStream::connect(addr).is_err());
}
