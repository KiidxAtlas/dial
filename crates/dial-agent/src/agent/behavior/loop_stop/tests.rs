use super::*;

fn stopped(kind: LoopKind, repeated: &str) -> Stopped {
    Stopped {
        evidence: LoopEvidence::new(kind, repeated),
        reply: format!("Let me look again.\n{repeated}"),
    }
}

fn stop(stopped: &Stopped, retrying: bool) -> Stop<'_> {
    Stop {
        stopped,
        reason: "quoted the same code block 3 times",
        model: "test-model",
        request: json!({"model":"test-model","reasoning_effort":"high",
            "messages":[{"role":"user","content":"fix it"}]}),
        retrying,
    }
}

fn log(dir: &Path) -> LoopLog {
    LoopLog {
        site: Some(Site {
            dir: dir.join("loops"),
            session: "session-1".into(),
            step: 4,
        }),
        ..Default::default()
    }
}

fn saved(path: &Path) -> Value {
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

#[test]
fn a_record_holds_the_stop_and_what_the_next_reply_did() {
    let temp = tempfile::tempdir().unwrap();
    let mut log = log(temp.path());
    let looped = stopped(LoopKind::CodeBlock, "let a = 1;");

    let first = log.stop(stop(&looped, true)).unwrap().unwrap();
    let record = saved(&first);
    assert_eq!(record["kind"], "code_block");
    assert_eq!(record["repeated"], "let a = 1;");
    assert_eq!(record["request"]["reasoning_effort"], "high");
    assert_eq!(record["request"]["messages"][0]["content"], "fix it");
    assert_eq!((&record["stop"], &record["step"]), (&json!(1), &json!(4)));
    assert_eq!(record["redactions"], 0);
    assert!(record["next"].is_null());

    let second = log.stop(stop(&looped, true)).unwrap().unwrap();
    assert_eq!(saved(&first)["next"]["outcome"], "looped_again");
    log.settle("tool_call", &["read"]).unwrap();
    assert_eq!(
        saved(&second)["next"],
        json!({"outcome":"tool_call","tools":["read"]})
    );
    // Settled once; a later reply does not rewrite it.
    log.settle("answer", &[]).unwrap();
    assert_eq!(saved(&second)["next"]["outcome"], "tool_call");
}

#[test]
fn a_stop_without_a_site_is_counted_but_not_saved() {
    let mut log = LoopLog::default();
    let looped = stopped(LoopKind::ExactCycle, "again ");
    assert!(log.stop(stop(&looped, true)).unwrap().is_none());
    assert_eq!(log.stops, 1);
}

#[test]
fn records_and_notices_are_redacted() {
    let temp = tempfile::tempdir().unwrap();
    let secret = format!("sk-ant-api03-{}", "Ab3dEf6hIj".repeat(9));
    let looped = stopped(LoopKind::Statements, &format!("the key is {secret}"));
    let path = log(temp.path())
        .stop(stop(&looped, false))
        .unwrap()
        .unwrap();
    assert!(!std::fs::read_to_string(path).unwrap().contains(&secret));
    assert!(!redirect(&looped.evidence, &[], 1).contains(&secret));
}

#[test]
fn only_the_newest_records_are_kept() {
    let temp = tempfile::tempdir().unwrap();
    for at in 0..MAX_RECORDS + 3 {
        std::fs::write(temp.path().join(format!("{at:013}-0-1.json")), "{}").unwrap();
    }
    prune(temp.path());
    assert!(!temp.path().join(format!("{:013}-0-1.json", 2)).exists());
    assert!(temp.path().join(format!("{:013}-0-1.json", 3)).exists());
    assert_eq!(std::fs::read_dir(temp.path()).unwrap().count(), MAX_RECORDS);
}

#[test]
fn the_notice_names_the_loop_and_finished_work_then_asks_for_a_final_step() {
    let call = |id: &str, path: &str| {
        json!({"role":"assistant","tool_calls":[{"id":id,"type":"function",
            "function":{"name":"read","arguments":format!("{{\"path\":\"{path}\"}}")}}]})
    };
    let result = |id: &str| json!({"role":"tool","tool_call_id":id,"content":"ok"});
    let messages = [
        json!({"role":"user","content":"earlier"}),
        call("a", "old.rs"),
        result("a"),
        json!({"role":"user","content":"now"}),
        call("b", "new.rs"),
        result("b"),
        call("c", "unanswered.rs"),
        json!({"role":"user","content":"note","dial_transient":true}),
    ];
    let evidence = LoopEvidence::new(LoopKind::CodeBlock, "let a = 1;\nlet b = 2;");
    let first = redirect(&evidence, &messages, 1);
    assert!(first.contains("quoting the same code"), "{first}");
    assert!(first.contains("let a = 1; let b = 2;"), "{first}");
    assert!(first.contains("new.rs"), "{first}");
    // Earlier requests and calls without a result are not finished work of this one.
    assert!(!first.contains("old.rs"), "{first}");
    assert!(!first.contains("unanswered.rs"), "{first}");
    assert!(!first.contains("Make one tool call now"), "{first}");
    for stops in [MAX_REQUEST_STOPS - 1, MAX_REQUEST_STOPS + 5] {
        let later = redirect(&evidence, &messages, stops);
        assert!(later.contains("Make one tool call now"), "{later}");
    }

    let hesitation = LoopEvidence::new(LoopKind::Hesitation, "wait, actually, hold on");
    let notice = redirect(&hesitation, &messages, 1);
    assert!(
        notice.contains("second-guessing itself instead of acting"),
        "{notice}"
    );

    let empty_notice = empty_after_redirect(&messages);
    assert!(empty_notice.contains("empty"), "{empty_notice}");
    assert!(empty_notice.contains("new.rs"), "{empty_notice}");
}
