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
        |_, _| source.map(str::to_owned),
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
fn only_plain_single_file_prints_name_a_source_range() {
    let (_root, workspace) = fixture();
    let file = workspace.root().join("src/a.rs");
    for (command, expected) in [
        ("cat src/a.rs", Some((1, None))),
        ("head src/a.rs", Some((1, Some(10)))),
        ("head -n 5 src/a.rs", Some((1, Some(5)))),
        ("head -5 src/a.rs", Some((1, Some(5)))),
        ("sed -n '3,9p' src/a.rs", Some((3, Some(9)))),
        ("sed -n 3p src/a.rs", Some((3, Some(3)))),
        ("sed -n '3,$p' src/a.rs", Some((3, None))),
        ("sed -n '9,3p' src/a.rs", None),
        ("sed -n '/x/p' src/a.rs", None),
        ("sed '3,9p' src/a.rs", None),
        ("cat -n src/a.rs", None),
        ("cat src/a.rs src/b.rs", None),
        ("cat src/a.rs | wc -l", None),
        ("cat src/a.rs; rm src/a.rs", None),
        ("cat -", None),
        ("head -c 5 src/a.rs", None),
        ("tail src/a.rs", None),
    ] {
        assert_eq!(
            printed_range(&workspace, &call("bash", json!({"command":command}))),
            expected.map(|(start, end)| (file.clone(), start, end)),
            "{command}"
        );
    }
    let with = |extra: Value| {
        let mut arguments = json!({"command":"cat a.rs","cwd":"src"});
        arguments
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        printed_range(&workspace, &call("bash", arguments))
    };
    assert_eq!(with(json!({"timeout":5})), Some((file, 1, None)));
    for extra in [
        json!({"check":true}),
        json!({"output":{"head":3}}),
        json!({"session":"s"}),
        json!({"expected_exit_codes":[0]}),
    ] {
        assert_eq!(with(extra.clone()), None, "{extra}");
    }
}

#[test]
fn a_native_view_replaces_a_successful_result_but_follows_a_failed_one() {
    let (_root, workspace) = fixture();
    let request = call("bash", json!({"command":"cat a.rs"}));
    let mut passed = build_log();
    let shown = present(
        &workspace,
        &request,
        &mut passed,
        None,
        48_000,
        Some("VIEW"),
    );
    assert_eq!(shown.body, "VIEW");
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
