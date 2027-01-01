//! Image attachments, external path permissions and visual inspection.
use super::*;

#[test]
fn image_read_attaches_validated_bytes_without_persisting_base64() {
    let server = serve(vec![
        Reply::Call("read", json!({"path":"tiny.png"})),
        Reply::Text("a pixel"),
    ]);
    let e = env(&server.url, "auto");
    let png = base64::Engine::decode(&base64::engine::general_purpose::STANDARD,
        "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jRZkAAAAASUVORK5CYII=").unwrap();
    std::fs::write(e.project.path().join("tiny.png"), png).unwrap();
    let backend = make_backend(&e.config).unwrap();
    let session = Session::create(
        &e.layout,
        SessionMeta {
            model: "scripted".into(),
        },
    )
    .unwrap();
    let mut a = Agent::interactive(
        &e.config,
        backend,
        e.layout.clone(),
        session,
        None,
        None,
        Arc::new(AtomicBool::new(false)),
    )
    .unwrap();
    let mut ui = Recorder::default();
    a.turn("read the image", &mut ui).unwrap();
    assert_eq!(ui.images.len(), 1);
    assert_eq!(ui.images[0]["path"], "tiny.png");
    let requests = server.requests.lock();
    assert!(
        requests[1]["messages"]
            .to_string()
            .contains("data:image/png;base64,")
    );
    let saved = std::fs::read_to_string(a.session().path().unwrap()).unwrap();
    assert!(saved.contains("sha256"));
    assert!(!saved.contains("data:image/png;base64,"));
}

#[test]
fn user_supplied_external_image_reaches_the_model_with_unknown_capabilities() {
    let server = serve(vec![Reply::Text("image received")]);
    let e = env(&server.url, "auto");
    let outside = tempfile::tempdir().unwrap();
    let image = outside.path().join("Screenshot 1.png");
    let encoded = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aY4cAAAAASUVORK5CYII=";
    std::fs::write(
        &image,
        base64::Engine::decode(&base64::engine::general_purpose::STANDARD, encoded).unwrap(),
    )
    .unwrap();
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    let ui = &mut Recorder::default();
    a.turn(&format!("Inspect @\"{}\"", image.display()), ui)
        .unwrap();
    assert_eq!(ui.images.len(), 1);
    assert_eq!(ui.images[0]["path"], "Screenshot 1.png");
    let requests = server.requests.lock();
    let user = requests[0]["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["role"] == "user")
        .unwrap();
    assert_eq!(
        user["content"][1]["image_url"]["url"],
        format!("data:image/png;base64,{encoded}")
    );
    let saved = std::fs::read_to_string(a.session().path().unwrap()).unwrap();
    assert!(saved.contains("Screenshot 1.png"));
    assert!(!saved.contains(encoded));
}

#[test]
fn pasted_external_image_attaches_and_rereads_without_a_workspace_copy() {
    check_external_image_access("ask", false);
    check_external_image_access("auto", true);
}

fn check_external_image_access(approval: &str, grants_directory: bool) {
    let outside = tempfile::tempdir().unwrap();
    let image = outside.path().join("pasted image.png");
    let other = outside.path().join("not supplied.png");
    let encoded = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aY4cAAAAASUVORK5CYII=";
    let pixels =
        base64::Engine::decode(&base64::engine::general_purpose::STANDARD, encoded).unwrap();
    std::fs::write(&image, &pixels).unwrap();
    std::fs::write(&other, &pixels).unwrap();
    let server = serve(vec![
        Reply::Call("read", json!({"path":image})),
        Reply::Call("read", json!({"path":other})),
        Reply::Text("Image reads checked."),
    ]);
    let e = env(&server.url, approval);
    let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
    // Refuse any additional access. Full auto independently grants ordinary directories.
    let mut ui = Recorder {
        deny: true,
        ..Default::default()
    };
    let report = a
        .turn(
            &format!("\"{}\" this is what it looks like", image.display()),
            &mut ui,
        )
        .unwrap();
    assert_eq!(report.outcome, TurnOutcome::Completed);
    assert_eq!(
        ui.images.len(),
        2 + usize::from(grants_directory),
        "the attachment, its reread and a sibling read from a granted directory each preview"
    );
    let reads: Vec<_> = ui
        .results
        .iter()
        .filter(|(name, _, _)| name == "read")
        .collect();
    assert!(!reads[0].2, "supplied image may be reread directly");
    assert_eq!(
        !reads[1].2, grants_directory,
        "the sibling requires separate directory access in {approval} mode: {reads:?}"
    );
    let requests = server.requests.lock();
    for request in &requests[..2] {
        assert!(
            request["messages"]
                .to_string()
                .contains(&format!("data:image/png;base64,{encoded}")),
            "the original pixels reach inference"
        );
        assert!(
            request["messages"]
                .to_string()
                .contains("\"detail\":\"high\"")
        );
    }
    assert!(
        !e.project.path().join(".cache").exists(),
        "no shell copy needed"
    );
}

#[test]
fn visual_source_edits_disclose_missing_inspection_without_a_review_round() {
    for explicit_finish in [false, true] {
        let stop = || {
            if explicit_finish {
                Reply::Call(
                    "plan",
                    json!({"action":"finish","outcome":"completed","summary":"style updated"}),
                )
            } else {
                Reply::Text("style updated")
            }
        };
        let server = serve(vec![
            Reply::Call(
                "write",
                json!({"path":"style.css","content":"body { color: green; }\n"}),
            ),
            stop(),
        ]);
        let mut e = env(&server.url, "auto");
        e.config.verification.enabled = false;
        let mut a = agent_with(&e, None, Arc::new(AtomicBool::new(false)));
        let mut ui = Recorder::default();
        let report = a.turn("Add the requested rule.", &mut ui).unwrap();
        assert_eq!(
            std::fs::read_to_string(e.project.path().join("style.css")).unwrap(),
            "body { color: green; }\n"
        );
        let requests = server.requests.lock();
        assert_eq!(requests.len(), 2, "no visual review round is added");
        assert!(report.text.contains("Visual inspection was not completed"));
        assert!(
            ui.text.contains("Visual inspection was not completed"),
            "the limitation reaches the actual streamed UI"
        );
        assert_eq!(report.outcome, dial::agent::TurnOutcome::Completed);
        if explicit_finish {
            let finishes: Vec<_> = ui
                .results
                .iter()
                .filter(|(name, _, _)| name == "finish")
                .collect();
            assert_eq!(finishes.len(), 1, "the first completion is accepted");
            assert!(!finishes[0].2, "a completion is not a tool failure");
            assert_eq!(
                a.session().control_state()["reliability"]["stats"]["runtime_errors"],
                0
            );
        }
    }
}
