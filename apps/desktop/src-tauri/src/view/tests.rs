use super::*;
use crate::cli::Preview;
use crate::preview;
use serde_json::json;

fn workspace() -> Workspace {
    Workspace::new("/home/ada/work/app", Some("/home/ada"))
}

#[test]
fn recovered_transcript_exposes_each_turn_identity_to_desktop() {
    let mut model = Model::default();
    assert!(model.load_recovery_snapshot(&json!({
        "session_id":"s1", "seq":1, "busy":false, "pending_approvals":[], "question":null, "todo":[],
        "messages":[
            {"role":"user","content":"Introduce yourself","dial_identity_name":"Atlas"},
            {"role":"assistant","content":"Hello."},
            {"role":"user","content":"Introduce yourself","dial_identity_name":"Dial"},
            {"role":"assistant","content":"Hi."},
            {"role":"user","content":"Older prompt"}
        ]
    })));
    let names: Vec<_> = model
        .conversation
        .entries()
        .iter()
        .enumerate()
        .filter(|(_, entry)| matches!(entry, Entry::User(_)))
        .map(|(index, entry)| {
            serde_json::to_value(entry_view(index, entry, &workspace(), &model)).unwrap()
        })
        .map(|row| row.get("identityName").cloned())
        .collect();
    assert_eq!(names, [Some(json!("Atlas")), Some(json!("Dial")), None]);
}

fn image_call(arguments: &str, result: Option<dial_client::ToolOutcome>) -> ToolEntry {
    ToolEntry {
        call_id: "g1".into(),
        name: "image_gen".into(),
        arguments: arguments.into(),
        result,
        ..ToolEntry::default()
    }
}

fn outcome(ok: Option<bool>, changed: &[&str]) -> dial_client::ToolOutcome {
    dial_client::ToolOutcome {
        is_error: ok != Some(true),
        outcome_known: ok.is_some(),
        changed_paths: changed.iter().map(|p| (*p).to_owned()).collect(),
        ..dial_client::ToolOutcome::default()
    }
}

#[test]
fn transcript_outcomes_require_execution_evidence() {
    use TranscriptOutcome::*;
    let view = |name: &str, ok, process, data| {
        ToolView::new(
            0,
            &ToolEntry {
                name: name.into(),
                arguments: r#"{"command":"cargo test","cwd":"crate"}"#.into(),
                result: Some(dial_client::ToolOutcome {
                    process,
                    data,
                    ..outcome(Some(ok), &[])
                }),
                ..ToolEntry::default()
            },
            &workspace(),
        )
    };
    assert_eq!(view("search", false, None, None).outcome, Some(ToolError));
    assert_eq!(view("web_search", true, None, None).tool_id, "web_search");
    assert_eq!(
        view("search_web", true, None, None).activity,
        ToolActivity::WebSearch
    );
    let evidence = json!({"provider":"exa", "cached":true, "intent":"docs", "note":null, "results":[
        {"url":"https://example.org/", "title":"Guide", "snippet":"[2026-02-01] Example"}
    ]});
    let mut data = evidence.clone();
    data["results"][0]["internal"] = json!(true);
    let card = view("web_search", true, None, Some(data.clone()));
    assert_eq!(serde_json::to_value(card.search).unwrap(), evidence);
    data["locked"] = json!("example 1.2.3 · npm");
    data["results"][0]["origin"] = json!({"provider":"exa","cached":true,"branch":"primary"});
    let projected = view("web_search", true, None, Some(data.clone()));
    let projected = serde_json::to_value(projected.search).unwrap();
    assert_eq!(projected["locked"], data["locked"]);
    assert_eq!(
        projected["results"][0]["origin"],
        data["results"][0]["origin"]
    );
    data["provider"] = Value::Null;
    data["note"] = json!("One query failed");
    let mixed = view("web_search", true, None, Some(data.clone()));
    assert_eq!(
        mixed.search.unwrap().note.as_deref(),
        Some("One query failed")
    );
    for (name, ok, value) in [
        ("web_search", false, data.clone()),
        ("search", true, data),
        ("web_search", true, json!({"results":[null]})),
    ] {
        assert!(view(name, ok, None, Some(value)).search.is_none());
    }
    assert_eq!(view("bash", false, None, None).outcome, Some(ToolError));
    for (name, data, expected) in [
        (
            "verify",
            json!({"call_form":{"kind":"schema","executed":false}}),
            InvalidInvocation,
        ),
        (
            "memory",
            json!({"call_form":{"kind":"invalid_arguments","executed":false}}),
            InvalidInvocation,
        ),
        (
            "eval",
            json!({"error_kind":"unsupported_operation"}),
            UnsupportedOperation,
        ),
        (
            "web_search",
            json!({"error_kind":"provider_unavailable"}),
            ProviderUnavailable,
        ),
        ("web_search", json!({"error_kind":"cancelled"}), Cancelled),
        (
            "read",
            json!({"error_kind":"provider_unavailable"}),
            ToolError,
        ),
        (
            "eval",
            json!({"call_form":{"kind":"schema","executed":true}}),
            ToolError,
        ),
    ] {
        assert_eq!(
            view(name, false, None, Some(data.clone())).outcome,
            Some(expected),
            "{name}"
        );
        assert_ne!(
            view(name, true, None, Some(data)).outcome,
            Some(expected),
            "{name}"
        );
    }
    let command = |ok, exit| {
        view(
            "bash",
            ok,
            Some(json!({"started":true,"exit_code":exit})),
            None,
        )
    };
    let failed = command(false, 1);
    assert_eq!(failed.outcome, Some(CommandFailed));
    let passed = command(true, 0);
    assert_eq!(passed.outcome, Some(CommandSucceeded));
    assert_eq!(failed.retry_key, passed.retry_key);
    assert_eq!(
        command(true, 1).outcome,
        None,
        "an accepted nonzero exit is not a pass"
    );
    let expected = Some(json!({"expected_exit_codes":[1]}));
    let process = Some(json!({"started":true,"exit_code":1}));
    let accepted = view("bash", true, process.clone(), expected.clone());
    assert_eq!(accepted.outcome, Some(ExpectedExit));
    assert!(accepted.retry_key.is_none());
    assert_eq!(accepted.facts, ["exit code: 1"]);
    assert_eq!(
        view("bash", false, process, expected).outcome,
        Some(CommandFailed)
    );
    let cancelled = view(
        "bash",
        false,
        Some(json!({"started":true,"signal":15,"cancelled":true})),
        None,
    );
    assert_eq!(cancelled.outcome, Some(Cancelled));
    assert!(cancelled.retry_key.is_none());
    let check = ToolEntry {
        name: "shell".into(),
        arguments: r#"{"command":"cargo test","check":true}"#.into(),
        result: Some(dial_client::ToolOutcome {
            process: Some(json!({"started":true,"exit_code":1})),
            ..outcome(Some(false), &[])
        }),
        ..ToolEntry::default()
    };
    assert_eq!(
        ToolView::new(0, &check, &workspace()).outcome,
        Some(CheckFailed)
    );

    let verify = |ok, rows| view("verify", ok, None, Some(json!({"results":rows})));
    let failed = verify(
        false,
        json!([
            {"command":"cargo test","ran":true,"status":"code_failed"},
            {"command":"cargo fmt --check","ran":true,"status":"passed"}
        ]),
    );
    let passed = verify(
        true,
        json!([{"command":"cargo test","ran":true,"status":"passed"}]),
    );
    assert_eq!(failed.outcome, Some(CheckFailed));
    assert_eq!(passed.outcome, Some(CheckPassed));
    assert!(failed.retry_key.is_some());
    assert_eq!(failed.retry_key, passed.retry_key);
    assert_eq!(
        verify(true, json!([{"ran":false,"reused":true,"status":"passed"}])).outcome,
        Some(CheckReused)
    );
    assert_eq!(
        verify(
            false,
            json!([{"ran":true,"status":"environment_unavailable"}])
        )
        .outcome,
        Some(CheckIncomplete)
    );
    assert_eq!(
        view(
            "verify",
            true,
            None,
            Some(json!({"mode":"plan","ran":false}))
        )
        .outcome,
        None
    );
}

#[test]
fn an_edit_shows_its_hunks_instead_of_the_patch_and_receipt() {
    let edit = |text: &str| {
        let tool = ToolEntry {
            call_id: "e1".into(),
            name: "edit".into(),
            arguments: r#"{"input":"[src/calc.py#E1A8]\nPUT 2.=2:\n+    return a + b"}"#.into(),
            result: Some(dial_client::ToolOutcome {
                text: text.into(),
                ..outcome(Some(true), &["/home/ada/work/app/src/calc.py"])
            }),
            ..ToolEntry::default()
        };
        ToolView::new(0, &tool, &workspace())
    };
    let view = edit(
        "[src/calc.py#BA1A]\nupdated (+1 -1 lines)\n1:def add(a, b):\n2:    return a + b\n\n\
         change preview (+1 -1 lines)\n@@ -1,2 +1,2 @@\n def add(a, b):\n-    return a - b\n\
         +    return a + b\n[final newline added]\n\n[Edit churn: run a check]",
    );
    assert_eq!(view.input, None);
    assert_eq!(
        view.output,
        Some(Block {
            caption: "diff",
            text: "@@ -1,2 +1,2 @@\n def add(a, b):\n-    return a - b\n+    return a + b\n\
                   [final newline added]"
                .into(),
        })
    );

    // Several files, or no hunks: the full result, which names each file, and the arguments.
    for text in [
        "[a.py#1]\n\nchange preview (+1 -0 lines)\n@@ -1 +1,2 @@\n+x\n[b.py#2]\n\
         \nchange preview (+1 -0 lines)\n@@ -1 +1,2 @@\n+y",
        "[a.py#1]\nno changes",
    ] {
        let view = edit(text);
        assert_eq!(view.input.unwrap().caption, "arguments");
        assert_eq!(view.output.unwrap().caption, "result");
    }
}

#[test]
fn line_counts_come_from_result_data_else_a_single_file_preview_header() {
    let call = |text: &str, paths: &[&str], data: Option<Value>| {
        let tool = ToolEntry {
            call_id: "w1".into(),
            name: "write".into(),
            result: Some(dial_client::ToolOutcome {
                text: text.into(),
                data,
                ..outcome(Some(true), paths)
            }),
            ..ToolEntry::default()
        };
        ToolView::new(0, &tool, &workspace()).line_counts
    };
    let count = |path: &str, added, removed| LineCount {
        path: path.into(),
        added,
        removed,
    };
    // A whole-file write reports its totals as data, for every file it changed.
    let both = call(
        "created 3319 supplied bytes (81 lines) to a.ts",
        &["/home/ada/work/app/a.ts", "/home/ada/work/app/b.ts"],
        Some(json!({"line_counts": [
            {"path": "/home/ada/work/app/a.ts", "added": 81, "removed": 0},
            {"path": "/home/ada/work/app/b.ts", "added": 2, "removed": 5},
        ]})),
    );
    assert_eq!(both, vec![count("a.ts", 81, 0), count("b.ts", 2, 5)]);
    // Older results: the header's totals, even when the hunks below were cut short.
    let old = call(
        "[a.ts#1]\nupdated (+3 -0 lines)\n\nchange preview (+300 -2 lines)\n@@ -1 +1,300 @@\n+x\n[diff preview truncated; read the changed region for full content]",
        &["/home/ada/work/app/a.ts"],
        None,
    );
    assert_eq!(old, vec![count("a.ts", 300, 2)]);
    assert!(
        call(
            "created 2 supplied bytes (1 lines) to a.ts",
            &["/home/ada/work/app/a.ts"],
            None
        )
        .is_empty()
    );
}

#[test]
fn generated_images_show_inline_from_changed_paths_else_the_output_argument() {
    let w = workspace();
    let args = r#"{"prompt":"a kite","output":"art/kite.png"}"#;
    // Live result: every written image inside the workspace, in order; other files are skipped.
    let live = image_call(
        args,
        Some(outcome(
            Some(true),
            &[
                "/home/ada/work/app/art/kite.png",
                "/home/ada/work/app/art/kite-2.png",
                "/home/ada/work/app/notes.txt",
                "/elsewhere/kite.png",
            ],
        )),
    );
    assert_eq!(
        ToolView::new(0, &live, &w).images,
        [
            "/home/ada/work/app/art/kite.png",
            "/home/ada/work/app/art/kite-2.png"
        ]
    );
    // Resumed history without changed paths or a known outcome still shows the requested output.
    let resumed = image_call(args, Some(outcome(None, &[])));
    assert_eq!(
        ToolView::new(0, &resumed, &w).images,
        [std::path::Path::new("/home/ada/work/app")
            .join("art/kite.png")
            .to_string_lossy()]
    );
    // Running, failed, escaping or non-image outputs, and other tools, show nothing.
    assert!(
        ToolView::new(0, &image_call(args, None), &w)
            .images
            .is_empty()
    );
    let failed = image_call(args, Some(outcome(Some(false), &[])));
    assert!(ToolView::new(0, &failed, &w).images.is_empty());
    for output in ["../x.png", "/etc/x.png", "art/kite.txt"] {
        let call = image_call(
            &format!(r#"{{"output":"{output}"}}"#),
            Some(outcome(Some(true), &[])),
        );
        assert!(ToolView::new(0, &call, &w).images.is_empty(), "{output}");
    }
    // Any tool shows the image files it wrote; only `image_gen` falls back to its output argument.
    let mut write = live.clone();
    write.name = "write".into();
    assert_eq!(
        ToolView::new(0, &write, &w).images,
        [
            "/home/ada/work/app/art/kite.png",
            "/home/ada/work/app/art/kite-2.png"
        ]
    );
    let mut resumed_write = resumed.clone();
    resumed_write.name = "write".into();
    assert!(ToolView::new(0, &resumed_write, &w).images.is_empty());
}

#[test]
fn consolidated_image_tool_keeps_history_preview() {
    let mut call = image_call(r#"{"output":"art/kite.png"}"#, Some(outcome(None, &[])));
    let old = ToolView::new(0, &call, &workspace());
    call.name = "image_generate".into();
    call.arguments = r#"{"action":"generate","output":"art/kite.png"}"#.into();
    let new = ToolView::new(0, &call, &workspace());
    assert_eq!(new.key, old.key);
    assert_eq!(new.activity, ToolActivity::Image);
    assert_eq!(new.images, old.images);
    assert_eq!(new.images.len(), 1);
}

#[test]
fn a_read_shows_the_images_it_viewed() {
    let w = workspace();
    let read = |ok: Option<bool>, text: &str| ToolEntry {
        call_id: "r1".into(),
        name: "read".into(),
        arguments: r#"{"paths":["shots/a.png","shots/b (1).jpg"]}"#.into(),
        result: Some(dial_client::ToolOutcome {
            text: text.into(),
            ..outcome(ok, &[])
        }),
        ..ToolEntry::default()
    };
    let receipt = "Image: shots/a.png (1298289 bytes; attached to the next model request when vision is available)\n\
         Image: shots/b (1).jpg (52 bytes; attached to the next model request when vision is available)\n\
         Image: shots/a.png (1298289 bytes; attached to the next model request when vision is available)\n\
         Image: /elsewhere/c.png (9 bytes; attached to the next model request when vision is available)\n\
         Image: art/logo.svg rasterized from SVG; attached to the next model request when vision is available\n\
         Image: notes.png (not a receipt)";
    // Each viewed image inside the workspace, once, in order; converted sources and prose are not.
    assert_eq!(
        ToolView::new(0, &read(Some(true), receipt), &w).images,
        ["shots/a.png", "shots/b (1).jpg"].map(|path| {
            std::path::Path::new("/home/ada/work/app")
                .join(path)
                .to_string_lossy()
                .into_owned()
        })
    );
    assert!(
        ToolView::new(0, &read(Some(false), receipt), &w)
            .images
            .is_empty()
    );
    // Text from other tools that looks like a receipt shows nothing.
    let mut bash = read(Some(true), receipt);
    bash.name = "bash".into();
    assert!(ToolView::new(0, &bash, &w).images.is_empty());
    // Many images: the row keeps the first few.
    let many: String = (0..20)
        .map(|i| format!("Image: shots/{i}.png (1 bytes; attached)\n"))
        .collect();
    assert_eq!(
        ToolView::new(0, &read(Some(true), &many), &w).images.len(),
        8
    );
}

#[test]
fn retained_tool_images_survive_live_and_replayed_results() {
    let uri = format!("artifact://{}", "b".repeat(64));
    let mut model = Model::starting();
    for event in [
        json!({"event":"tool_result", "call_id":"live", "name":"browser", "is_error":false, "data":{"artifact":{"uri":uri}}}),
        json!({"event":"replay_message", "message":{"role":"tool", "tool_call_id":"replayed", "dial_images":[{"uri":uri}, {"uri":"artifact://../outside"}]}}),
    ] {
        model.apply(crate::engine::Update::Message(dial_client::Message::Event(
            dial_client::Event {
                kind: event["event"].as_str().unwrap().into(),
                body: event,
            },
        )));
        let Some(Entry::Tool(tool)) = model.conversation.entries().last() else {
            panic!("missing tool row")
        };
        assert_eq!(
            ToolView::new(0, tool, &workspace()).images.as_slice(),
            std::slice::from_ref(&uri)
        );
    }
}

#[test]
fn received_mail_from_live_notices_keeps_every_available_character_but_not_typed_alerts() {
    let mut model = Model::starting();
    let preview = "Message from task-1 (reviewer) to parent: <button>stop</button>\nsecond line";
    let peer = "Project peer session-42 sent a coordination message.";
    for message in [preview, peer, "Message from an unknown source"] {
        feed(&mut model, json!({"event":"notice", "message":message}));
    }
    feed(
        &mut model,
        json!({"event":"notice", "kind":"interrupted", "lane":"alert", "message":preview}),
    );
    let rows = serde_json::to_value(Snapshot::new(&model, Some(&workspace()), 0).entries).unwrap();
    assert_eq!(
        rows[0],
        json!({"kind":"received", "source":"workerNotice", "sender":"task-1 (reviewer)", "text":preview})
    );
    assert_eq!(
        rows[1],
        json!({"kind":"received", "source":"peerNotice", "sender":"session-42", "text":peer})
    );
    assert_eq!(rows[2]["kind"], "notice");
    assert_eq!(rows[3]["lane"], "alert");
}

#[test]
fn workspace_abbreviates_home_and_relativizes_paths() {
    let w = workspace();
    assert_eq!(w.display, "~/work/app");
    assert_eq!(w.name, "app");
    assert_eq!(w.relative("/home/ada/work/app/src/a.rs"), "src/a.rs");
    assert_eq!(
        w.relative("/home/ada/work/apple/a.rs"),
        "/home/ada/work/apple/a.rs"
    );
    assert_eq!(w.relative("/home/ada/work/app"), "/home/ada/work/app");
    assert_eq!(Workspace::new("/srv/x/", None).name, "x");
    assert_eq!(Workspace::new("/srv/x", None).display, "/srv/x");
    assert_eq!(
        Workspace::new("/home/adam/x", Some("/home/ada")).display,
        "/home/adam/x",
        "a sibling with the same prefix is not home"
    );
    assert_eq!(Workspace::new("/home/ada", Some("/home/ada/")).display, "~");
    // Windows `canonicalize` roots are shown in their ordinary form, home abbreviated.
    let win = Workspace::new(r"\\?\C:\Users\ada\app", Some(r"C:\Users\ada"));
    assert_eq!((win.display.as_str(), win.name.as_str()), (r"~\app", "app"));
    assert_eq!(win.root, r"\\?\C:\Users\ada\app");
    assert_eq!(
        Workspace::new(r"\\?\UNC\srv\share\app", None).display,
        r"\\srv\share\app"
    );
    // Paths reported in either form are relative to a root in either form.
    for path in [
        r"\\?\C:\Users\ada\app\src\a.rs",
        r"C:\Users\ada\app\src\a.rs",
    ] {
        assert_eq!(win.relative(path), r"src\a.rs", "{path}");
    }
    let plain = Workspace::new(r"C:\Users\ada\app", None);
    assert_eq!(
        plain.relative(r"\\?\C:\Users\ada\app\src\a.rs"),
        r"src\a.rs"
    );
    assert_eq!(
        win.relative(r"C:\Users\ada\apple\a.rs"),
        r"C:\Users\ada\apple\a.rs"
    );
}

#[test]
fn sidebar_shows_each_session_once_even_if_history_repeats_it() {
    let w = workspace();
    let mut model = preview::model(Preview::Session, &w.root);
    let count = model.sessions.len();
    model.sessions.push(model.sessions[0].clone());
    assert_eq!(Snapshot::new(&model, Some(&w), 0).sessions.len(), count);
}

#[test]
fn sessions_show_what_runs_in_other_tabs() {
    let w = workspace();
    let model = preview::model(Preview::Session, &w.root);
    let mut snap = Snapshot::new(&model, Some(&w), crate::time::now());
    let listed = snap.sessions[2].id.clone();
    let activity = HashMap::from([
        (
            listed.clone(),
            Activity {
                title: "ignored".into(),
                state: ActivityState::NeedsAnswer,
            },
        ),
        (
            "fresh".to_owned(),
            Activity {
                title: "First turn".into(),
                state: ActivityState::Running,
            },
        ),
        (
            "idle".to_owned(),
            Activity {
                title: "Idle".into(),
                state: ActivityState::Idle,
            },
        ),
    ]);
    let count = snap.sessions.len();
    snap.show_activity(&activity);
    // A running session the list lacks is added on top; an idle one is not.
    assert_eq!(snap.sessions.len(), count + 1);
    assert_eq!(
        (
            snap.sessions[0].id.as_str(),
            snap.sessions[0].title.as_str()
        ),
        ("fresh", "First turn")
    );
    assert!(snap.sessions[0].running && !snap.sessions[0].waiting);
    let row = snap.sessions.iter().find(|s| s.id == listed).unwrap();
    assert!(row.running && row.waiting);
    assert_eq!(row.activity, Some(ActivityState::NeedsAnswer));
    assert!(!snap.sessions.iter().any(|s| s.id == "idle"));
}

/// The UI's side of [`patch`]: apply changed fields, the new tail and individual row updates.
fn apply(prev: &Snapshot, patch: &serde_json::Map<String, Value>) -> Value {
    let mut out = serde_json::to_value(prev).unwrap();
    let object = out.as_object_mut().unwrap();
    for (key, value) in patch {
        if matches!(
            key.as_str(),
            "entriesFrom" | "entriesTail" | "entriesUpdates"
        ) {
            continue;
        }
        object.insert(key.clone(), value.clone());
    }
    if let Some(from) = patch.get("entriesFrom").and_then(Value::as_u64) {
        let entries = object["entries"].as_array_mut().unwrap();
        entries.truncate(from as usize);
        entries.extend(patch["entriesTail"].as_array().unwrap().iter().cloned());
    }
    if let Some(updates) = patch.get("entriesUpdates").and_then(Value::as_array) {
        let entries = object["entries"].as_array_mut().unwrap();
        for update in updates {
            entries[update[0].as_u64().unwrap() as usize] = update[1].clone();
        }
    }
    out
}

#[test]
fn old_row_updates_do_not_serialize_unchanged_history() {
    let w = workspace();
    let model = preview::model(Preview::Session, &w.root);
    let mut prev = Snapshot::new(&model, Some(&w), 0);
    prev.entries = vec![prev.entries[0].clone(); 100];
    let mut next = prev.clone();
    let changed = Arc::new(EntryView::User {
        text: "An updated prompt".into(),
        images: 0,
        identity_name: None,
        voice: false,
    });
    next.entries[0] = changed.clone();
    next.entries[50] = changed.clone();
    let expected_updates = json!([[0, changed], [50, changed]]);

    let delta = patch(&prev, &next);
    assert_eq!(json!(delta), json!({"entriesUpdates": expected_updates}));
    assert_eq!(apply(&prev, &delta), serde_json::to_value(&next).unwrap());

    next.entries.push(changed);
    let delta = patch(&prev, &next);
    assert_eq!(delta["entriesFrom"], prev.entries.len());
    assert_eq!(delta["entriesTail"].as_array().unwrap().len(), 1);
    assert_eq!(delta["entriesUpdates"], expected_updates);
    assert_eq!(apply(&prev, &delta), serde_json::to_value(&next).unwrap());

    next.entries.truncate(75);
    let delta = patch(&prev, &next);
    assert_eq!(delta["entriesFrom"], 75);
    assert_eq!(delta["entriesTail"], json!([]));
    assert_eq!(delta["entriesUpdates"], expected_updates);
    assert_eq!(apply(&prev, &delta), serde_json::to_value(&next).unwrap());
}

#[test]
fn reasoning_preference_projects_only_the_effective_boolean_into_snapshot_updates() {
    let mut model = Model::starting();
    let default = Snapshot::new(&model, None, 0);
    assert_eq!(
        serde_json::to_value(&default).unwrap()["showThinking"],
        true
    );

    let folded = crate::model::SavedSetting {
        value: json!(false),
        redacted: false,
        scope: Some("project".into()),
    };
    model.settings = Some(HashMap::from([("ui.show_thinking".into(), folded)]));
    let saved = Snapshot::new(&model, None, 0);
    model.settings.as_mut().unwrap().clear();
    let reset = Snapshot::new(&model, None, 0);

    for (from, to, expected) in [(&default, &saved, false), (&saved, &reset, true)] {
        let delta = patch(from, to);
        assert_eq!(json!(delta), json!({"showThinking": expected}));
        assert_eq!(apply(from, &delta), serde_json::to_value(to).unwrap());
    }
}

#[test]
fn published_snapshots_send_only_what_changed() {
    let w = workspace();
    let model = preview::model(Preview::Session, &w.root);
    let first = Snapshot::new(&model, Some(&w), 0);
    let mut first = first;
    first.settings_page = Some(Arc::new(SettingsView {
        saved_revision: 1,
        tabs: vec![],
        settings: vec![],
    }));
    let mut published = Published::default();

    let event = published.advance(first.clone()).unwrap();
    assert_eq!((event.seq, event.base), (1, 0));
    assert_eq!(event.full.as_ref(), Some(&first));
    assert!(
        published.advance(first.clone()).is_none(),
        "nothing changed"
    );

    // A reply streams: only the last entry and the title change.
    let mut next = first.clone();
    next.title = "Renamed".into();
    let last = next.entries.len() - 1;
    next.entries[last] = Arc::new(EntryView::Assistant {
        text: "still streaming".into(),
        reasoning: String::new(),
        streaming: true,
        abandoned: false,
        speech_queued: false,
    });
    let event = published.advance(next.clone()).unwrap();
    assert_eq!((event.seq, event.base), (2, 1));
    let patch = event.patch.unwrap();
    let mut keys: Vec<&str> = patch.keys().map(String::as_str).collect();
    keys.sort();
    assert_eq!(keys, ["entriesFrom", "entriesTail", "title"]);
    assert_eq!(patch["entriesFrom"], last);
    assert_eq!(apply(&first, &patch), serde_json::to_value(&next).unwrap());

    let mut refresh = next.clone();
    refresh.settings_page = next.settings_page.as_deref().cloned().map(Arc::new);
    assert!(
        published.advance(refresh.clone()).is_none(),
        "equal page without a new saved read"
    );
    Arc::make_mut(refresh.settings_page.as_mut().unwrap()).saved_revision += 1;
    let delta = published.advance(refresh.clone()).unwrap().patch.unwrap();
    assert_eq!(delta.len(), 1);
    assert_eq!(delta["settingsPage"]["savedRevision"], 2);
    assert_eq!(
        apply(&next, &delta),
        serde_json::to_value(&refresh).unwrap()
    );
    let next = refresh;

    // Undoing a turn shortens the transcript.
    let mut shorter = next.clone();
    shorter.entries.truncate(2);
    let patch = published.advance(shorter.clone()).unwrap().patch.unwrap();
    assert_eq!(patch["entriesFrom"], 2);
    assert_eq!(patch["entriesTail"], json!([]));
    assert_eq!(
        apply(&next, &patch),
        serde_json::to_value(&shorter).unwrap()
    );

    let at = published.current(|| unreachable!("already published"));
    assert_eq!((at.seq, &at.snapshot), (4, &shorter));
}

#[test]
fn model_inventory_is_replaced_or_cleared_in_the_same_patch_as_the_worker() {
    let w = workspace();
    let first_model = preview::model(Preview::Empty, &w.root);
    let mut first = Snapshot::new(&first_model, Some(&w), 0);
    first.engine_id = Some(1);
    assert!(Arc::ptr_eq(&first.models, &first_model.models));
    let mut starting = first.clone();
    starting.engine_id = Some(2);
    starting.models = Model::starting().models;
    assert_eq!(
        patch(&first, &starting),
        json!({"engineId": 2, "models": []})
            .as_object()
            .unwrap()
            .clone()
    );

    let mut discovered = starting.clone();
    discovered.models = first.models.clone();
    let delta = patch(&starting, &discovered);
    assert_eq!(delta.len(), 1);
    assert_eq!(delta["models"][0]["modelId"], "claude-sonnet-4-5");
    assert_eq!(delta["models"][0]["vision"], true);
    assert_eq!(delta["models"][0]["audio"], false);
    assert_eq!(
        apply(&starting, &delta),
        serde_json::to_value(&discovered).unwrap()
    );
}

#[test]
fn the_first_request_publishes_a_snapshot() {
    let w = workspace();
    let model = preview::model(Preview::Session, &w.root);
    let snap = Snapshot::new(&model, Some(&w), 0);
    let mut published = Published::default();
    let at = published.current(|| snap.clone());
    assert_eq!((at.seq, &at.snapshot), (1, &snap));
    assert!(published.advance(snap).is_none());
}

#[test]
fn the_session_preview_snapshot_covers_every_row_kind() {
    let w = workspace();
    let model = preview::model(Preview::Session, &w.root);
    let snap = Snapshot::new(&model, Some(&w), crate::time::now());

    assert_eq!(snap.connection, ConnectionView::Preview);
    assert!(snap.turn_running);
    assert!(!snap.can_send);
    assert_eq!(snap.title, "Rate limiting for the public API");
    assert_eq!(snap.approvals.len(), 1);
    assert_eq!(snap.plan.len(), 4);
    assert_eq!(snap.plan[2].status, "in_progress");
    assert_eq!(
        snap.stats,
        StatsView {
            running: 1,
            succeeded: 8,
            failed: 2
        }
    );
    assert_eq!(
        snap.changes
            .iter()
            .map(|c| (c.dir.as_str(), c.name.as_str()))
            .collect::<Vec<_>>(),
        [
            ("src/server/", "limiter.rs"),
            ("src/server/", "router.rs"),
            ("src-tauri/icons/", "128x128@2x.png")
        ]
    );
    assert!(
        snap.sessions
            .iter()
            .any(|s| s.selected && s.meta.ends_with("· 24 messages"))
    );

    let tools: Vec<&ToolView> = snap
        .entries
        .iter()
        .filter_map(|e| match &**e {
            EntryView::Tool(t) => Some(&**t),
            _ => None,
        })
        .collect();
    let edit = tools.iter().find(|t| t.key == "tool:c3").unwrap();
    assert_eq!(edit.state, ToolState::Succeeded);
    assert_eq!(edit.label, "Edit");
    assert_eq!(edit.changed_paths, ["src/server/limiter.rs"]);
    let image = tools.iter().find(|t| t.key == "tool:c6g").unwrap();
    assert_eq!(
        image.images,
        ["/home/ada/work/app/src-tauri/icons/128x128@2x.png"]
    );
    assert!(edit.images.is_empty());
    let failed = tools.iter().find(|t| t.key == "tool:c5").unwrap();
    assert_eq!(failed.state, ToolState::Failed);
    assert_eq!(failed.facts, ["status: error"]);
    let running = tools.iter().find(|t| t.key == "tool:c7").unwrap();
    assert_eq!(running.state, ToolState::Running);
    assert_eq!(running.progress.as_deref(), Some("8 of 12 tests passed"));
    assert_eq!(running.output.as_ref().unwrap().caption, "output");
}

#[test]
fn snapshots_serialize_with_camel_case_tags() {
    let w = workspace();
    let model = preview::model(Preview::Session, &w.root);
    let value = serde_json::to_value(Snapshot::new(&model, Some(&w), 0)).unwrap();
    assert_eq!(value["connection"], json!({"state": "preview"}));
    assert_eq!(value["turnRunning"], json!(true));
    assert_eq!(value["workspace"]["display"], json!("~/work/app"));
    let kinds: Vec<&str> = value["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["kind"].as_str().unwrap())
        .collect();
    for kind in ["user", "assistant", "tool", "notice"] {
        assert!(kinds.contains(&kind), "{kind} missing from {kinds:?}");
    }
    let tool = value["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["kind"] == "tool")
        .unwrap();
    assert!(tool.get("changedPaths").is_some());
    assert_eq!(
        value["approvals"][0]["approvalId"],
        json!("preview-approval")
    );

    let live = serde_json::to_value(ConnectionView::Live {
        model: "m".into(),
        engine_version: Some("1.0".into()),
    })
    .unwrap();
    assert_eq!(
        live,
        json!({"state": "live", "model": "m", "engineVersion": "1.0"})
    );
}

#[test]
fn questions_become_answerable_items_or_plain_text() {
    let request = json!({
        "question_id": "q1", "generation": 2, "session_id": "s1",
        "questions": [
            {"id": "a", "header": "Push", "question": " Which remote? ",
             "options": [{"label": "origin", "description": "fork"}, {"label": ""}, {"label": "up"}],
             "recommended": 1},
            {"id": "b", "question": "Also?", "options": [], "multi": true, "recommended": 3},
            {"question": "no id is dropped", "options": []}
        ]
    });
    let view = question_view(&request);
    assert_eq!(view.id, "q1");
    assert_eq!(view.items.len(), 2);
    let first = &view.items[0];
    assert_eq!(
        (first.header.as_deref(), first.text.as_str()),
        (Some("Push"), "Which remote?")
    );
    let labels: Vec<_> = first.options.iter().map(|o| o.label.as_str()).collect();
    assert_eq!(labels, ["origin", "up"]);
    assert_eq!(first.options[0].description.as_deref(), Some("fork"));
    assert_eq!(first.recommended, Some(1));
    assert!(view.items[1].multi);
    assert_eq!(view.items[1].recommended, None, "out of range");

    // Without its identity, or in an older shape, the text shows but is not answerable.
    let old = question_view(&json!({"question": "Which?"}));
    assert_eq!(
        (old.id.as_str(), old.items[0].text.as_str()),
        ("", "Which?")
    );
    let anonymous = question_view(&json!({"questions": [{"id": "a", "question": "First?"}]}));
    assert_eq!(
        (anonymous.id.as_str(), anonymous.items[0].text.as_str()),
        ("", "First?")
    );
    assert_eq!(
        question_view(&json!({})).items[0].text,
        "Dial is asking a question."
    );
}

#[test]
fn the_model_view_prefers_state_and_labels_from_the_list() {
    use crate::model::{CurrentModel, ModelOption};
    let mut model = Model::starting();
    assert_eq!(ModelView::of(&model), None);
    model.connection = Some(crate::model::Connection::Live {
        model: "claude-opus".into(),
        engine_version: None,
    });
    let named = ModelView::of(&model).unwrap();
    assert_eq!(
        (named.provider.as_str(), named.label.as_str()),
        ("", "claude-opus")
    );

    model.current_model = Some(CurrentModel {
        provider: "anthropic".into(),
        model_id: "claude-opus".into(),
        thinking: Some("high".into()),
        levels: vec!["low".into(), "high".into()],
        thinking_settable: true,
        ..CurrentModel::default()
    });
    model.models = vec![ModelOption {
        provider: "anthropic".into(),
        model_id: "claude-opus".into(),
        label: "Claude Opus".into(),
        created_at: None,
        context_window: None,
        reasoning: true,
        thinking_levels: vec![],
        default_thinking: None,
        vision: Some(true),
        audio: None,
        video: None,
        configured: true,
        favorite: false,
        local: false,
        listed: false,
        catalog_only: false,
        local_engine: None,
        memory_fit: None,
        role_readiness: None,
    }]
    .into();
    model.approval = Some("ask".into());
    let value = serde_json::to_value(Snapshot::new(&model, None, 0)).unwrap();
    assert_eq!(value["workspace"], json!(null));
    assert_eq!(value["approval"], json!("ask"));
    assert_eq!(value["model"]["label"], json!("Claude Opus"));
    assert_eq!(value["model"]["modelId"], json!("claude-opus"));
    assert_eq!(value["model"]["thinking"], json!("high"));
    assert_eq!(value["model"]["thinkingSettable"], json!(true));
    assert_eq!(value["model"]["acceptsImages"], json!(true));
}

#[test]
fn image_support_comes_from_the_list_else_from_ready_for_the_starting_model() {
    use crate::model::CurrentModel;
    let mut model = Model::starting();
    model.connection = Some(crate::model::Connection::Live {
        model: "m1".into(),
        engine_version: None,
    });
    model.ready_image_input = Some(true);
    assert_eq!(ModelView::of(&model).unwrap().accepts_images, Some(true));
    let current = |id: &str| CurrentModel {
        provider: "p".into(),
        model_id: id.into(),
        ..CurrentModel::default()
    };
    model.current_model = Some(current("m1"));
    let row = |id: &str| json!({"provider":"p", "model_id":id});
    model.models = [row("m1"), row("m2")]
        .iter()
        .filter_map(crate::model::ModelOption::from_wire)
        .collect::<Vec<_>>()
        .into();
    assert_eq!(ModelView::of(&model).unwrap().accepts_images, Some(true));
    // After a switch, `ready` says nothing about the new model.
    model.current_model = Some(current("m2"));
    assert_eq!(ModelView::of(&model).unwrap().accepts_images, None);
    let mut text_only = row("m2");
    text_only["vision"] = json!(false);
    model.models = vec![crate::model::ModelOption::from_wire(&text_only).unwrap()].into();
    assert_eq!(ModelView::of(&model).unwrap().accepts_images, Some(false));
}

#[test]
fn the_empty_preview_has_no_selected_session() {
    let w = workspace();
    let model = preview::model(Preview::Empty, &w.root);
    let snap = Snapshot::new(&model, Some(&w), 0);
    assert!(snap.entries.is_empty());
    assert!(!snap.sessions.is_empty());
    assert!(snap.sessions.iter().all(|s| !s.selected));
}

fn feed(model: &mut Model, body: Value) {
    let kind = body["event"].as_str().unwrap_or_default().to_owned();
    model
        .conversation
        .apply_event(&dial_client::Event { kind, body });
}

#[test]
fn tool_activity_is_stable_across_live_cards_and_reopened_records() {
    use ToolActivity::*;
    let w = workspace();
    let cases = [
        ("grep", json!({"pattern":"fn main"}), Search),
        (
            "search",
            json!({"action":"text","pattern":"fn main"}),
            Search,
        ),
        ("search", json!({"action":"not_a_selector"}), Other),
        ("read", json!({"path":"src/lib.rs"}), Read),
        ("read", json!({"action":"file","path":"src/lib.rs"}), Read),
        (
            "read",
            json!({"action":"inspect","kind":"data","path":"src/lib.rs"}),
            Inspect,
        ),
        (
            "read",
            json!({"action":"file","path":"https://example.test/","fetch":true}),
            Web,
        ),
        ("ast_edit", json!({}), Edit),
        ("edit", json!({"action":"structural"}), Edit),
        ("bash", json!({"command":"cargo test","check":true}), Verify),
        (
            "shell",
            json!({"action":"run","command":"cargo test","check":true}),
            Verify,
        ),
        ("shell", json!({"command":"cargo test","check":"true"}), Run),
        ("bg", json!({"action":"list"}), Jobs),
        ("jobs", json!({"action":"list","check":true}), Jobs),
        ("verify", json!({"plan":true}), VerifyPlan),
        ("verify", json!({"targets":["parser"]}), Verify),
        ("task", json!({"action":"question"}), Workers),
        ("agent", json!({"action":"verify"}), Workers),
        ("request_directory", json!({"path":"src"}), Ask),
        ("ask", json!({"action":"directory","path":"src"}), Ask),
        ("extension", json!({"check":true}), Other),
    ];
    for (name, args, activity) in cases {
        let mut model = preview::model(Preview::Empty, &w.root);
        feed(&mut model, json!({"event":"ready","session_id":"s"}));
        feed(
            &mut model,
            json!({"event":"tool_arguments","index":0,"id":"c","name":name,"delta":args.to_string()}),
        );
        feed(
            &mut model,
            json!({"event":"tool_call","call_id":"c","name":name,"summary":"summary"}),
        );
        // A preview hides the arguments in the card, and the same label can describe unrelated tools.
        feed(
            &mut model,
            json!({"event":"tool_card","call_id":"c","label":"Verify","target":"target","preview":"preview"}),
        );
        let project = |model: &Model| {
            let Some(Entry::Tool(tool)) = model.conversation.entries().last() else {
                panic!("missing {name} tool row");
            };
            assert_eq!(tool.name, name);
            let view = ToolView::new(0, tool, &w);
            assert_eq!(view.key, "tool:c");
            assert_eq!(view.activity, activity, "{name} {args}");
            assert_eq!(view.check, activity == Verify, "{name} {args}");
            view
        };
        let live = project(&model);
        assert_eq!(live.label, "Verify");
        assert_eq!(live.input.unwrap().caption, "preview");

        model.conversation.load_history(Some("s"), &[
            json!({"role":"assistant","tool_calls":[{"id":"c","type":"function","function":{"name":name,"arguments":args.to_string()}}]}),
            json!({"role":"tool","tool_call_id":"c","content":"recorded","is_error":false}),
        ]);
        assert_eq!(project(&model).label, name);
    }
}

#[test]
fn reopened_calls_without_a_card_name_their_target_from_arguments() {
    let w = workspace();
    let cases = [
        (
            "bash",
            json!({"command":"cargo test\n  -p demo"}),
            "cargo test -p demo",
        ),
        ("read", json!({"file_path":"src/lib.rs"}), "src/lib.rs"),
        ("grep", json!({"pattern":"fn main","path":"src"}), "fn main"),
        ("glob", json!({"pattern":"**/*.vue"}), "**/*.vue"),
        ("read", json!({"paths":["a.rs"]}), "a.rs"),
        ("read", json!({"paths":["a.rs","b.rs"]}), "2 paths"),
        ("todo", json!({"todos":[]}), ""),
    ];
    for (name, args, target) in cases {
        let mut model = preview::model(Preview::Empty, &w.root);
        feed(&mut model, json!({"event":"ready","session_id":"s"}));
        model.conversation.load_history(Some("s"), &[
            json!({"role":"assistant","tool_calls":[{"id":"c","type":"function","function":{"name":name,"arguments":args.to_string()}}]}),
            json!({"role":"tool","tool_call_id":"c","content":"recorded","is_error":false}),
        ]);
        let Some(Entry::Tool(tool)) = model.conversation.entries().last() else {
            panic!("missing {name} tool row");
        };
        let view = ToolView::new(0, tool, &w);
        assert_eq!(view.label, name);
        assert_eq!(view.target, target, "{name} {args}");
    }
}

#[test]
fn a_plan_receipt_without_argument_deltas_is_not_a_passed_check() {
    let w = workspace();
    let mut model = preview::model(Preview::Empty, &w.root);
    feed(&mut model, json!({"event":"ready","session_id":"s"}));
    feed(
        &mut model,
        json!({"event":"tool_call","call_id":"c","name":"verify","summary":"plan"}),
    );
    feed(
        &mut model,
        json!({"event":"tool_result","call_id":"c","name":"verify","is_error":false,"status":"ok","data":{"mode":"plan","ran":false}}),
    );
    let Some(Entry::Tool(tool)) = model.conversation.entries().last() else {
        panic!("missing verify tool row");
    };
    assert!(tool.arguments.is_empty());
    let view = ToolView::new(0, tool, &w);
    assert_eq!(view.activity, ToolActivity::VerifyPlan);
    assert!(!view.check);
}

/// A session with `turns` turns, each an answer and three settled `read` calls.
fn long_session(w: &Workspace, turns: usize, output: &str) -> Model {
    let mut model = preview::model(Preview::Empty, &w.root);
    feed(&mut model, json!({"event": "ready", "session_id": "long"}));
    for turn in 0..turns {
        model.conversation.push_user(&format!("prompt {turn}"), 0);
        feed(
            &mut model,
            json!({"event": "text", "delta": "word ".repeat(400)}),
        );
        for call in 0..3 {
            let id = format!("c{turn}-{call}");
            feed(
                &mut model,
                json!({"event": "tool_call", "call_id": id, "name": "read", "summary": "src/lib.rs"}),
            );
            feed(
                &mut model,
                json!({"event": "tool_result", "call_id": id, "name": "read", "text": output, "is_error": false, "status": "ok", "changed_paths": []}),
            );
        }
    }
    model
}

#[test]
fn reused_rows_match_a_fresh_build_and_only_changed_rows_are_rebuilt() {
    let w = workspace();
    let mut model = long_session(&w, 2, "output");
    feed(
        &mut model,
        json!({"event": "tool_call", "call_id": "run", "name": "bash", "summary": "cargo test"}),
    );
    let mut views = EntryViews::default();
    let first = Snapshot::reusing(&model, Some(&w), 0, &mut views);
    assert_eq!(first, Snapshot::new(&model, Some(&w), 0));
    let running = first.entries.len() - 1;

    // The running call settles and an answer starts: earlier rows are shared, the rest rebuilt.
    feed(
        &mut model,
        json!({"event": "tool_result", "call_id": "run", "name": "bash", "text": "ok", "is_error": false, "status": "ok", "changed_paths": []}),
    );
    feed(
        &mut model,
        json!({"event": "text", "delta": "All tests pass."}),
    );
    let next = Snapshot::reusing(&model, Some(&w), 0, &mut views);
    assert_eq!(next, Snapshot::new(&model, Some(&w), 0));
    assert_eq!(next.entries.len(), running + 2);
    assert!((0..running).all(|i| Arc::ptr_eq(&first.entries[i], &next.entries[i])));
    assert!(!Arc::ptr_eq(
        &first.entries[running],
        &next.entries[running]
    ));

    // A shorter transcript (an undone turn) drops the rows past its end.
    model.conversation.load_history(
        Some("long"),
        &[json!({"role": "user", "content": "only this"})],
    );
    let shorter = Snapshot::reusing(&model, Some(&w), 0, &mut views);
    assert_eq!(shorter, Snapshot::new(&model, Some(&w), 0));
    assert_eq!(shorter.entries.len(), 1);

    // Rows show paths relative to the workspace, so a different workspace rebuilds every row.
    let mut model = long_session(
        &w,
        1,
        "Image: /home/ada/work/app/shot.png (10 bytes; image/png)",
    );
    let mut views = EntryViews::default();
    let here = Snapshot::reusing(&model, Some(&w), 0, &mut views);
    let other = Workspace::new("/home/ada/elsewhere", Some("/home/ada"));
    feed(&mut model, json!({"event": "text", "delta": "."}));
    let there = Snapshot::reusing(&model, Some(&other), 0, &mut views);
    assert_eq!(there, Snapshot::new(&model, Some(&other), 0));
    assert!(
        here.entries
            .iter()
            .zip(&there.entries)
            .all(|(a, b)| !Arc::ptr_eq(a, b))
    );
    assert_ne!(
        here.entries[2], there.entries[2],
        "the image is outside the other workspace"
    );
}

#[test]
#[ignore = "timing benchmark: cargo test --release snapshot_cost -- --ignored --nocapture"]
fn snapshot_cost_on_a_long_session() {
    let w = workspace();
    let mut model = long_session(&w, 300, &"line of tool output\n".repeat(300));
    model.conversation.push_user("last prompt", 0);
    let frames = 60;
    let mut views = EntryViews::default();
    for (name, reuse) in [("rebuild every row", false), ("reuse unchanged rows", true)] {
        let mut published = Published::default();
        published.advance(Snapshot::reusing(&model, Some(&w), 0, &mut views));
        let start = std::time::Instant::now();
        for i in 0..frames {
            feed(
                &mut model,
                json!({"event": "text", "delta": format!("token{i} ")}),
            );
            let snap = if reuse {
                Snapshot::reusing(&model, Some(&w), 0, &mut views)
            } else {
                Snapshot::new(&model, Some(&w), 0)
            };
            assert!(published.advance(snap).is_some());
        }
        let per_frame = start.elapsed().as_secs_f64() * 1000.0 / f64::from(frames);
        println!(
            "{} entries, {name}: {per_frame:.2} ms per frame",
            model.conversation.entries().len()
        );
    }
}

#[test]
fn speech_calls_keep_their_words_regardless_of_playback_outcome() {
    let call = |name: &str, arguments: &str, result: Option<Option<bool>>| {
        ToolView::new(
            0,
            &ToolEntry {
                call_id: "s1".into(),
                name: name.into(),
                arguments: arguments.into(),
                result: result.map(|ok| outcome(ok, &[])),
                ..ToolEntry::default()
            },
            &workspace(),
        )
        .spoken
    };
    for (name, args) in [
        (
            "speech",
            r#"{"action":"speak","text":"  Adding the limiter now. "}"#,
        ),
        ("speech.speak", r#"{"text":"Adding the limiter now."}"#),
        ("tts", r#"{"text":"Adding the limiter now."}"#),
    ] {
        for result in [None, Some(Some(true)), Some(Some(false)), Some(None)] {
            assert_eq!(
                call(name, args, result).as_deref(),
                Some("Adding the limiter now."),
                "{name}, result {result:?}"
            );
        }
    }
    // Other actions, other tools, blank text and partial arguments are not speech.
    assert_eq!(
        call(
            "speech",
            r#"{"action":"stop","text":"x"}"#,
            Some(Some(true))
        ),
        None
    );
    assert_eq!(call("bash", r#"{"text":"x"}"#, Some(Some(true))), None);
    assert_eq!(call("tts", r#"{"text":"   "}"#, Some(Some(true))), None);
    assert_eq!(
        call("speech", r#"{"action":"speak","text":"Add"#, None),
        None
    );
}

#[test]
fn the_session_preview_speaks_one_line_and_rate_limits_another() {
    let model = preview::model(Preview::Session, "/home/ada/work/app");
    let snapshot = Snapshot::new(&model, Some(&workspace()), 0);
    let value = serde_json::to_value(&snapshot).expect("snapshot serializes");
    let speech: Vec<_> = value["entries"]
        .as_array()
        .expect("entries")
        .iter()
        .filter(|e| e["label"] == "Speak")
        .map(|e| (e["state"].clone(), e["spoken"].clone()))
        .collect();
    assert_eq!(
        speech,
        [
            (
                json!("succeeded"),
                json!("I found the router and an existing clock. Adding the limiter now.")
            ),
            (json!("failed"), json!("Checking the build once more.")),
        ]
    );
}

#[test]
fn files_a_shell_command_changed_show_on_its_row_and_in_changes() {
    let mut model = Model::starting();
    for body in [
        json!({"event": "tool_call", "call_id": "run", "name": "bash", "summary": "python edit.py"}),
        json!({"event": "tool_result", "call_id": "run", "name": "bash", "text": "ok", "is_error": false, "status": "ok", "changed_paths": [], "observed_paths": ["/w/src/a.rs"]}),
    ] {
        feed(&mut model, body);
    }
    assert_eq!(model.changed_paths(), [("/w/src/a.rs".to_owned(), 1)]);
    let snap = Snapshot::new(&model, Some(&workspace()), 0);
    let row = snap
        .entries
        .iter()
        .find_map(|entry| match &**entry {
            EntryView::Tool(tool) => Some(tool),
            _ => None,
        })
        .unwrap();
    assert!(row.paths_observed);
    assert_eq!(row.changed_paths.len(), 1);
    assert!(row.changed_paths[0].ends_with("src/a.rs"));
}
