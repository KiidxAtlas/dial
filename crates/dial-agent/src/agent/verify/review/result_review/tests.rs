use super::*;

#[test]
fn a_sample_keeps_the_first_lines_and_the_rare_layouts() {
    // Two format comments share a layout, so rarity alone would hide the unit.
    let mut log = vec!["# station: birch".to_owned(), "# unit: F".to_owned()];
    log.extend((0..20).map(|n| format!("req=r{n} msg=\"ok\" status=200")));
    log[14] = "req=r12 msg=\"saw status=500\" status=200".into();
    let text = log.join("\n");
    let shown = sample("app.log", &text, false).unwrap();
    assert!(shown.contains("2: # unit: F\n"), "{shown}");
    assert!(
        shown.contains("15: req=r12 msg=\"saw status=500\""),
        "{shown}"
    );
    assert!(shown.ends_with("(6 of 22 lines shown)"), "{shown}");
    let cut = sample("app.log", &format!("{text}\nreq=r20 ms"), true).unwrap();
    assert!(!cut.contains("req=r20"), "{cut}");
    assert!(cut.ends_with("(6 of more than 22 lines shown)"), "{cut}");
    assert!(sample("empty.log", "", false).is_none());
}

#[test]
fn a_verdict_is_the_last_json_line_and_must_name_its_problem() {
    let wrong =
        "Rules…\n{\"wrong\": true, \"record\": \"r7\", \"problem\": \"takes the quoted status\"}\n";
    assert_eq!(
        parse(wrong).unwrap().unwrap().problem,
        "takes the quoted status"
    );
    assert_eq!(parse("ok\n```\n{\"wrong\": false}\n```").unwrap(), None);
    for unusable in ["looks right", "{\"wrong\": true}", ""] {
        assert!(parse(unusable).is_err(), "{unusable:?}");
    }
}

#[test]
fn only_code_that_uses_the_flagged_input_tests_a_finding() {
    let record = r#"req=a msg="saw status=500" status=200"#;
    let open = |quoted: &str| {
        let evidence = Evidence {
            text: String::new(),
            inputs: vec![
                ("logs/day.log".into(), format!("{record}\n")),
                ("codes.csv".into(), "code,name\n".into()),
            ],
        };
        let mut review = ResultReview::default();
        assert_eq!(review.status(), "not_run");
        review.started();
        let verdict = parse(&json!({"wrong":true,"record":quoted,"problem":"quoted status","counterexample":"expected 200, got 500"}).to_string());
        let message = review.settle(verdict, &evidence).unwrap();
        assert_eq!(review.status(), "unresolved");
        assert!(
            message["content"]
                .as_str()
                .unwrap()
                .contains("expected 200, got 500")
        );
        assert!(
            message["content"]
                .as_str()
                .unwrap()
                .contains("quoted status")
        );
        review
    };
    let numbered = format!("7: {record}");
    let outputs = ["failed.txt".to_owned()];
    let inline = format!("assert parse('{record}') == 200");
    let escaped = r#"python3 -c "assert parse('req=a msg=\"saw status=500\" status=200') == 200""#;
    let printed = format!("echo '{record}'; test -s failed.txt");
    for (code, tested) in [
        (
            "assert count('logs/day.log') == int(open('failed.txt').read())",
            true,
        ),
        (inline.as_str(), true),
        (escaped, true),
        ("true", false),
        ("cat logs/day.log failed.txt", false),
        ("head logs/day.log", false),
        ("assert count('logs/day.log') == 0", false),
        (
            "assert count('logs/other.log') == read('failed.txt')",
            false,
        ),
        ("assert count('codes.csv') == read('failed.txt')", false),
        ("echo logs/day.log; test -s failed.txt", false),
        (printed.as_str(), false),
        ("printf x > logs/day.log; test -s failed.txt", false),
    ] {
        let mut review = open(&numbered);
        assert!(review.note().contains("quoted status"));
        review.observe(code, &outputs, None);
        assert_eq!(review.note().is_empty(), tested, "{code}");
        assert_eq!(review.has_untested(), !tested, "{code}");
    }
    // For a rule without a verbatim record, any sampled input can be compared with the result.
    let mut review = open("dates are UTC");
    review.observe("head codes.csv", &outputs, None);
    assert!(review.has_untested());
    let mut output = ToolOutput::ok(String::new());
    let code = "dial.check('codes.csv vs failed.txt', actual == expected)";
    for path in ["codes.csv", "failed.txt"] {
        output
            .execution
            .eval_reads
            .insert(path.into(), String::new());
        assert!(review.has_untested());
        review.observe(code, &outputs, Some(&output));
    }
    assert_eq!(review.status(), "tested");
}

#[test]
fn a_failed_review_is_not_a_clean_verdict() {
    let evidence = Evidence {
        text: String::new(),
        inputs: vec![],
    };
    for (reply, status) in [
        ("malformed", "skipped"),
        (r#"{"wrong":false}"#, "no_finding"),
    ] {
        let mut review = ResultReview::default();
        review.started();
        assert!(review.settle(parse(reply), &evidence).is_none());
        assert_eq!(review.status(), status);
        assert!(!review.has_untested());
    }
}

#[test]
fn the_reviewer_sees_commands_and_output_but_not_the_models_reasoning() {
    let messages = [
        json!({"role":"user","content":"count them"}),
        json!({"role":"assistant","content":"The status is always last.","tool_calls":[
            {"id":"1","function":{"name":"bash","arguments":"{\"command\":\"a = 1\\nprint(a)\"}"}}
        ]}),
        json!({"role":"tool","tool_call_id":"1","content":"1"}),
    ];
    let work = recorded_work(&messages);
    assert_eq!(work, "### bash\ncommand:\na = 1\nprint(a)\n--- output\n1");
}
