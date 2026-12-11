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
                "Omni · Retrieval: focused search",
                "Omni · Retrieval: no extra context suggested",
                "Omni · Retrieval: unavailable · continuing without advice",
            ]
        );
    });
    assert_eq!(service.requests().len(), 3);
}
