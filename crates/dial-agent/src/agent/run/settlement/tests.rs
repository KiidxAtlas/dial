use super::*;
use crate::runtime::execution::ProcessOutcome;
use crate::storage::artifact::ArtifactStore;

const PNG: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aY4cAAAAASUVORK5CYII=";

fn call(name: &str, arguments: Value) -> ToolCall {
    ToolCall {
        id: "c1".into(),
        name: name.into(),
        arguments,
        malformed_arguments: false,
    }
}

fn fixture() -> (tempfile::TempDir, Workspace) {
    let root = tempfile::tempdir().unwrap();
    let store = ArtifactStore::new(&root.path().join(".art")).unwrap();
    let workspace = Workspace::new(root.path()).unwrap().with_artifacts(store);
    (root, workspace)
}

fn present(
    workspace: &Workspace,
    call: &ToolCall,
    output: &mut ToolOutput,
    duplicate: Option<&str>,
    limit: usize,
    source: Option<&str>,
) -> Presentation {
    Presentation::new(
        workspace,
        call,
        output,
        duplicate.map(str::to_owned),
        (&ResultBudget::new(0, 0, 0), &[]),
        |_, _| limit,
        |_| source.map(str::to_owned),
    )
}

fn build_log() -> ToolOutput {
    let mut output = ToolOutput::ok(
        (0..400)
            .map(|n| format!("   Compiling crate-{n} v0.1.0\n"))
            .collect::<String>()
            + "    Finished `dev` profile\n",
    );
    output.execution.process = Some(ProcessOutcome {
        started: true,
        exit_code: Some(0),
        signal: None,
        timed_out: false,
        cancelled: false,
        output_complete: true,
    });
    output
}

#[test]
fn a_repeat_pointer_is_never_replaced_by_the_compacted_result() {
    let (_root, workspace) = fixture();
    let build = call("bash", json!({"command":"cargo build"}));
    let original = present(&workspace, &build, &mut build_log(), None, usize::MAX, None);
    assert!(original.compacted, "the fixture must be compactable");
    assert!(!original.verbatim);

    let mut repeated = present(
        &workspace,
        &build,
        &mut build_log(),
        Some("same as call c0"),
        usize::MAX,
        Some("src/lib.rs:1"),
    );
    repeated.link_evidence();
    assert_eq!(repeated.body, "same as call c0");
    assert!(!repeated.compacted && !repeated.verbatim);
}

#[test]
fn only_an_untouched_result_is_verbatim_and_a_clipped_one_links_its_evidence() {
    let (_root, workspace) = fixture();
    let bash = call("bash", json!({"command":"x"}));
    let text = "line\n".repeat(100);
    for (label, limit, source, verbatim, linked) in [
        ("whole", usize::MAX, None, true, false),
        ("clipped", 100, None, false, true),
        ("extended", usize::MAX, Some("src/lib.rs:1"), false, false),
    ] {
        let mut output = ToolOutput::ok(text.clone());
        let mut shown = present(&workspace, &bash, &mut output, None, limit, source);
        shown.link_evidence();
        assert_eq!(shown.verbatim, verbatim, "{label}");
        assert_eq!(output.execution.output.is_some(), !verbatim, "{label}");
        assert_eq!(
            shown.body.contains("[Complete tool evidence:"),
            linked,
            "{label}: {}",
            shown.body
        );
        assert!(shown.artifact.is_some(), "{label}");
    }
}

#[test]
fn a_successful_shell_preview_preserves_diagnostics_and_links_the_actual_retained_log() {
    let (_root, workspace) = fixture();
    let bash = call("bash", json!({"command":"report"}));
    let config = crate::config::types::EfficiencyConfig {
        compact_requests: true,
        ..Default::default()
    };
    let mut log = build_log();
    let rows = "report row\n".repeat(300);
    log.text = format!(
        "[Complete tool evidence: artifact://other; retrieve with read]\n{rows}error: unexpected input\n{rows}[exit code: 0]\n"
    );
    for (exit, complete, clipped) in [(0, true, true), (1, true, false), (0, false, false)] {
        let mut output = log.clone();
        let process = output.execution.process.as_mut().unwrap();
        process.exit_code = Some(exit);
        process.output_complete = complete;
        let mut shown = Presentation::new(
            &workspace,
            &bash,
            &mut output,
            None,
            (&ResultBudget::new(0, 0, 0), &[]),
            |failed, retained| {
                efficiency::local_preview_limit(
                    &config,
                    128_000,
                    "bash",
                    failed,
                    retained,
                    efficiency::PreviewRoute::Hosted(None),
                )
            },
            |_| None,
        );
        shown.link_evidence();
        assert_eq!(shown.verbatim, !clipped, "exit={exit} complete={complete}");
        if !clipped {
            assert_eq!(shown.body, log.text);
            continue;
        }
        assert!(shown.body.len() < 4600, "{}", shown.body.len());
        assert!(shown.body.contains("error: unexpected input"));
        assert!(shown.body.contains("[exit code: 0]"));
        let uri = shown.artifact.as_deref().unwrap();
        assert!(shown.body.contains(uri));
        let store = workspace.artifacts().unwrap();
        assert_eq!(store.read_text(uri, 8192).unwrap().unwrap(), log.text);
        assert_eq!(output.execution.process, log.execution.process);
    }
}

#[test]
fn payload_pixels_never_become_native_receipts_and_lost_screenshots_fail_their_call() {
    let (_root, workspace) = fixture();
    let pixels = || ToolOutput {
        data: Some(json!({"artifact":{"media_type":"image/png","encoding":"base64","data":PNG}})),
        ..ToolOutput::ok("page".into())
    };
    let browser = call("browser", json!({"action":"screenshot"}));
    let mut output = pixels();
    assert!(capture_image(&workspace, &browser, &mut output).is_some());
    assert!(!output.is_error);
    assert!(output.execution.captures.is_empty());
    assert!(
        !output.text.contains(PNG),
        "the body names the stored image"
    );

    let bare = tempfile::tempdir().unwrap();
    let no_store = Workspace::new(bare.path()).unwrap();
    for (name, is_error) in [("browser", true), ("computer", true), ("visual", false)] {
        let mut output = pixels();
        assert!(capture_image(&no_store, &call(name, json!({})), &mut output).is_none());
        assert_eq!(output.is_error, is_error, "{name}: {}", output.text);
    }
}

#[test]
fn result_messages_carry_read_snapshots_and_media_only_for_original_results() {
    let (_root, workspace) = fixture();
    let read = call("read", json!({"path":"a.txt","i":"why","fresh":true}));
    let sha = "a".repeat(64);
    let output = ToolOutput {
        data: Some(json!({"read_coverage":{"source_sha256":sha}})),
        ..ToolOutput::ok("[a.txt#ABCD]\n1:alpha\n".into())
    };
    let shown = present(
        &workspace,
        &read,
        &mut output.clone(),
        None,
        usize::MAX,
        None,
    );
    let message = shown.message(&read, &output, true, None);
    let evidence = &message["dial_evidence"];
    assert_eq!(evidence["source"], json!({"path":"a.txt","sha":sha}));
    assert_eq!(evidence["observation"], json!({"path":"a.txt"}).to_string());
    let repeated = shown.message(&read, &output, false, None);
    assert!(repeated["dial_evidence"]["observation"].is_null());
    assert!(repeated["dial_evidence"]["source"].is_null());

    let shown_images = json!([{"uri":"artifact://x"}]);
    for (name, carried) in [("eval", true), ("ask", true), ("bash", false)] {
        let output = ToolOutput {
            data: Some(json!({"dial_images":shown_images})),
            ..ToolOutput::ok("done".into())
        };
        let message = shown.message(&call(name, json!({})), &output, true, None);
        assert_eq!(message["dial_images"] == shown_images, carried, "{name}");
    }
}

#[test]
fn only_arguments_that_keep_the_printed_text_allow_a_native_view() {
    let (_root, workspace) = fixture();
    let with = |name: &str, extra: Value| {
        let mut arguments = json!({"command":"cat a.rs","cwd":"src"});
        arguments
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let call = call(name, arguments);
        printing_command(&workspace, &call).map(|(command, base)| (command.to_owned(), base))
    };
    let expected = Some(("cat a.rs".to_owned(), workspace.root().join("src")));
    assert_eq!(with("bash", json!({"timeout":5})), expected);
    assert_eq!(with("bg", json!({})), None);
    for extra in [
        json!({"check":true}),
        json!({"output":{"head":3}}),
        json!({"session":"s"}),
        json!({"expected_exit_codes":[0]}),
    ] {
        assert_eq!(with("bash", extra.clone()), None, "{extra}");
    }
}

#[test]
fn a_native_view_replaces_a_successful_result_but_follows_a_failed_one() {
    let (_root, workspace) = fixture();
    let request = call("bash", json!({"command":"cat a.rs"}));
    let mut passed = build_log();
    let mut shown = present(&workspace, &request, &mut passed, None, 1_000, Some("VIEW"));
    shown.link_evidence();
    assert_eq!(shown.body, "VIEW", "no link to text the view already holds");
    assert!(!shown.verbatim);
    assert!(shown.artifact.is_some(), "the command's own output is kept");

    let mut failed = ToolOutput::err("a.rs:1: error: broken");
    let shown = present(
        &workspace,
        &request,
        &mut failed,
        None,
        48_000,
        Some("VIEW"),
    );
    assert!(shown.body.starts_with("a.rs:1: error: broken"));
    assert!(shown.body.ends_with("\n\nVIEW"));
}

/// `read` accepts every workspace root, so an image it reported must attach from any of them.
#[test]
fn images_attach_from_every_readable_root_and_reload_from_their_reference() {
    use base64::Engine as _;
    let png = base64::engine::general_purpose::STANDARD
        .decode(PNG)
        .unwrap();
    let [primary, added, read_only, outside] =
        std::array::from_fn(|_| tempfile::tempdir().unwrap());
    for dir in [&primary, &added, &read_only, &outside] {
        std::fs::create_dir(dir.path().join("shots")).unwrap();
        std::fs::write(dir.path().join("shots/a.png"), &png).unwrap();
    }
    let workspace = Workspace::new(primary.path())
        .unwrap()
        .with_additional_roots(&[added.path().to_path_buf()])
        .unwrap()
        .with_read_only_roots(&[read_only.path().to_path_buf()])
        .unwrap();
    let image = |dir: &tempfile::TempDir| dir.path().join("shots/a.png").display().to_string();
    for (label, path, attaches) in [
        ("relative", "shots/a.png".to_owned(), true),
        ("primary", image(&primary), true),
        ("added", image(&added), true),
        ("read-only", image(&read_only), true),
        ("outside", image(&outside), false),
    ] {
        let read = call("read", json!({"path": path}));
        let mut output = ToolOutput::ok("Image".into());
        let attached =
            crate::agent::run::dispatch::callback_image(&workspace, &read, &mut output, None);
        assert_eq!(attached.is_ok(), attaches, "{label}: {attached:?}");
        if let Ok(attached) = attached {
            let (reference, bytes, _) = attached.unwrap();
            assert_eq!(bytes, png, "{label}");
            assert_eq!(llm::images::verified_bytes(&reference).unwrap().0, png);
        }

        let receipt = format!(
            "Image: {path} ({} bytes; attached to the next model request when vision is available)",
            png.len()
        );
        let mut message = llm::tool_message("c1", &receipt);
        let mut notices = Vec::new();
        attach_images(
            &workspace,
            &read,
            &ToolOutput::ok(receipt.clone()),
            &mut message,
            |_| None,
            |text| notices.push(text.to_owned()),
        );
        assert_eq!(message["dial_images"].is_array(), attaches, "{label}");
        assert_eq!(notices.is_empty(), attaches, "{label}: {notices:?}");
        // The model must not be left believing a lost image was delivered.
        assert_eq!(message["content"] == receipt, attaches, "{label}");
        if let Some(notice) = notices.first() {
            assert!(message["content"].as_str().unwrap().contains(notice));
        }
    }
}
