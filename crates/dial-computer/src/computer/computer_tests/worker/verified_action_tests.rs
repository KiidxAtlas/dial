use super::*;

#[test]
fn worker_exposes_verified_actions_and_task_record_helpers() {
    let (result, natives) = run_worker_with_natives(
        "const w = await desktop.window('12086');
         await w.act.press({ elementQuery: { role: 'button', title: 'Save' }, expect: { windowTitleContains: 'Saved' } });
         await w.act.fill({ elementQuery: { role: 'textfield', title: 'Save As' }, value: 'report.pdf' });
         await w.act.saveExport({ destinationPath: '/tmp/report.pdf', verify: { format: 'pdf' } });
         await desktop.task.start('t1', 'Export PDF');
         await desktop.task.get('t1');
         await desktop.task.list();
         await desktop.task.recordStep('t1', { stepId: 's1', description: 'Exported', outcome: 'verified', inputSent: true });
         await desktop.task.block({ taskId: 't1', stepId: 's2', kind: 'ambiguous_target', question: 'Which recipient?', options: ['a', 'b'] });
         await desktop.task.resume('t1', 'a');
         await desktop.task.complete('t1', { path: '/tmp/report.pdf' });",
        brave,
        false,
    );
    assert_eq!(result["ok"], true, "{result}");

    let methods: Vec<&str> = natives
        .iter()
        .filter_map(|m| m["method"].as_str())
        .collect();
    for expected in [
        "verifiedPress",
        "verifiedFill",
        "verifiedSaveExport",
        "taskStart",
        "taskGet",
        "taskList",
        "taskRecordStep",
        "taskBlock",
        "taskResume",
        "taskComplete",
    ] {
        assert!(
            methods.contains(&expected),
            "missing native method {expected} in {methods:?}"
        );
    }

    let press_req = natives
        .iter()
        .find(|m| m["method"] == "verifiedPress")
        .unwrap();
    assert_eq!(press_req["args"]["target"], "12086");
}

#[test]
fn worker_read_only_blocks_verified_mutations_and_task_writes_but_allows_task_reads() {
    let (res_read, natives_read) = run_worker_with_natives(
        "await desktop.task.list(); await desktop.task.get('t1');",
        brave,
        true,
    );
    assert_eq!(res_read["ok"], true, "{res_read}");
    assert!(natives_read.iter().any(|m| m["method"] == "taskList"));

    for code in [
        "const w = await desktop.window('12086'); await w.act.press({ elementQuery: { role: 'button' }, expect: { windowTitleContains: 'x' } });",
        "const w = await desktop.window('12086'); await w.act.fill({ elementQuery: { role: 'textfield' }, value: 'x' });",
        "const w = await desktop.window('12086'); await w.act.sequence([{action:'fill', elementQuery:{title:'Search'}, value:'x'}]);",
        "const w = await desktop.window('12086'); await w.act.background([{action:'fill', elementQuery:{title:'Search'}, value:'x'}]);",
        "await desktop.task.start('t1', 'goal');",
    ] {
        let (res, natives) = run_worker_with_natives(code, brave, true);
        assert_eq!(res["ok"], false, "{res}");
        assert!(!natives.iter().any(|m| {
            matches!(
                m["method"].as_str(),
                Some("verifiedPress" | "verifiedFill" | "verifiedSaveExport" | "taskStart")
            )
        }));
    }
}

#[test]
fn sequence_rechecks_control_and_target_and_advances_only_on_verified() {
    let code = "const w = await desktop.focusedWindow(); return await w.act.sequence([
        {action:'fill', elementQuery:{title:'Query'}, value:'x'},
        {action:'press', elementQuery:{role:'button'}, expect:{elementQuery:{title:'Results'}}}
    ]);";
    for case in [
        "stable",
        "focus",
        "pid",
        "control",
        "unknown",
        "not_applied",
        "abort",
    ] {
        let mut target = window("12086", "Search");
        target["focused"] = json!(true);
        let filled = std::cell::Cell::new(false);
        let (result, natives) = run_worker_with_fixture(
            code,
            |_| json!([target]),
            false,
            |message| match message["method"].as_str()? {
                "verifiedFill" => {
                    filled.set(true);
                    let outcome = match case {
                        "unknown" | "not_applied" => case,
                        _ => "verified",
                    };
                    Some(json!({"outcome": outcome}))
                }
                "verifiedPress" => Some(json!({"outcome":"verified"})),
                "getWindow" if filled.get() => {
                    let mut live = target.clone();
                    match case {
                        "focus" => live["focused"] = json!(false),
                        "pid" => live["pid"] = json!(2),
                        "abort" => return Some(json!({"isAbort":true,"message":"cancelled"})),
                        _ => {}
                    }
                    Some(live)
                }
                "controlState" if filled.get() && case == "control" => {
                    Some(json!({"active":false}))
                }
                _ => None,
            },
        );
        assert_eq!(result["ok"], case != "abort", "{case}: {result}");
        assert!(filled.get());
        assert_eq!(
            natives.iter().any(|m| m["method"] == "verifiedPress"),
            case == "stable",
            "{case}"
        );
        let steps = &result["payload"]["returnValue"];
        match case {
            "stable" => assert_eq!(steps[1]["outcome"], "verified"),
            "unknown" | "not_applied" => assert_eq!(steps, &json!([{"outcome":case}])),
            "abort" => {}
            _ => assert_eq!(steps[1]["inputSent"], false),
        }
    }
}

#[test]
fn invalid_sequence_is_rejected_before_any_action() {
    let (result, natives) = run_worker_with_natives(
        "const w = await desktop.window('12086');
         const fill = {action:'fill', elementQuery:{role:'textfield'}, value:'x'};
         const press = {action:'press', elementQuery:{role:'button'}};
         for (const steps of [[], Array(5).fill(fill), [fill, {...fill, elementRef:'e1'}],
            [fill, {...press, expect:{}}], [fill, {...press, expect:{elementQuery:{title:' '}}}],
            [fill, {...fill, elementQuery:{title:'Search',limit:1}}]]) {
            try { await w.act.sequence(steps); } catch { continue; }
            throw Error('invalid plan accepted');
         }",
        brave,
        false,
    );
    assert_eq!(result["ok"], true, "{result}");
    assert!(!natives.iter().any(|m| m["method"] == "verifiedFill"));
}

#[test]
fn background_call_batches_verified_ax_only_without_control() {
    let args = json!({"action":"call", "chain":[
        {"method":"window","args":["12086"]},
        {"method":"act.background","args":[[
            {"action":"fill","elementQuery":{"title":"Query"},"value":"x"},
            {"action":"press","elementQuery":{"title":"Find"},"expect":{"elementQuery":{"title":"Results"}}}
        ]]}
    ]});
    assert_eq!(computer_policy(&args), Policy::Exec);
    let action = parse_action(&args).unwrap();
    check_background_action(&action).unwrap();
    let ComputerAction::Call { chain, .. } = action else {
        unreachable!()
    };
    let code = render_computer_call(&chain).unwrap();
    for case in ["stable", "focus", "unknown"] {
        let filled = std::cell::Cell::new(false);
        let (result, calls) =
            run_worker_with_fixture(&code, brave, false, |msg| match msg["method"].as_str()? {
                "controlState" => Some(json!({"active":false})),
                "verifiedFill" => {
                    filled.set(true);
                    let outcome = if case == "unknown" { case } else { "verified" };
                    Some(json!({"outcome":outcome}))
                }
                "getWindow" if filled.get() && case == "focus" => {
                    let mut live = window("12086", "ClickUpLocal");
                    live["focused"] = json!(true);
                    Some(live)
                }
                "verifiedPress" => Some(json!({"outcome":"verified"})),
                _ => None,
            });
        assert_eq!(result["ok"], true, "{case}: {result}");
        assert!(filled.get());
        assert_eq!(
            calls.iter().any(|m| m["method"] == "verifiedPress"),
            case == "stable"
        );
        for call in calls {
            match call["method"].as_str().unwrap() {
                "verifiedFill" | "verifiedPress" => {
                    assert_eq!(call["args"]["takeover"], false);
                    assert_eq!(call["args"]["precondition"]["expectedPid"], 1);
                }
                "getWindow" | "capabilities" | "controlState" | "retire" => {}
                other => panic!("unexpected native {other}"),
            }
        }
    }
}

#[test]
fn background_rejects_keyboard_fallback_before_first_step() {
    let (result, calls) = run_worker_with_natives(
        "const w = await desktop.window('12086');
         const step = {action:'fill',elementQuery:{title:'Search'},value:'x'};
         await w.act.background([step, {...step, useKeyboard:true}]);",
        brave,
        false,
    );
    assert_eq!(result["ok"], false);
    assert!(!calls.iter().any(|m| m["method"] == "verifiedFill"));
}

#[test]
fn simultaneous_handle_reads_share_work_but_later_reads_refresh() {
    let (result, calls) = run_worker_with_fixture(
        "const w = () => desktop.window('12086');
         await Promise.all([w(), w()]); await w();
         const el = await desktop.ref('e1');
         await Promise.all([el.value(), el.bounds()]); return await el.value();",
        brave,
        true,
        |msg| (msg["method"] == "axNode").then(|| json!({"ref":"e1","value":"live"})),
    );
    assert_eq!(result["payload"]["returnValue"], "live", "{result}");
    for (method, count) in [("getWindow", 2), ("axNode", 3)] {
        assert_eq!(
            calls.iter().filter(|m| m["method"] == method).count(),
            count
        );
    }
}

#[test]
fn previews_capture_fresh_frames_without_files_or_duplicate_images() {
    let (result, calls) =
        run_worker_with_fixture(
            "const w = await desktop.window('12086');
         await w.screenshot({preview:true}); await w.screenshot({preview:true});
         return await desktop.screenshot({preview:true});",
            brave,
            true,
            |msg| {
                (msg["method"] == "capture").then(|| json!({
                "target":msg["args"]["target"], "width":1, "height":1,
                "coordinateWidth":1, "coordinateHeight":1, "sourceWidth":1, "sourceHeight":1,
                "data":"YWJj"
            }))
            },
        );
    let payload = &result["payload"];
    assert_eq!(payload["screenshots"], json!([]), "{result}");
    assert!(payload["returnValue"].get("path").is_none());
    let frames: Vec<_> = calls.iter().filter(|m| m["method"] == "capture").collect();
    assert_eq!(frames.len(), 3);
    assert_eq!(frames[0]["args"]["caps"]["maxWidth"], 100);
    let displays = payload["displays"].as_array().unwrap();
    assert_eq!(displays.iter().filter(|d| d["type"] == "image").count(), 2);
}

#[test]
fn targeted_observation_only_captures_on_a_miss() {
    for hits in 0..=2 {
        let (result, calls) = run_worker_with_fixture(
            "const w = await desktop.window('12086');
             return await w.observe({preferAx:{title:'Search'}});",
            brave,
            true,
            |msg| match msg["method"].as_str()? {
                "axQuery" => Some(json!(vec![json!({"ref":"e1","title":"Search"}); hits])),
                "capture" => Some(json!({"target":"12086","data":"YWJj","width":1,"height":1})),
                _ => None,
            },
        );
        assert_eq!(result["ok"], true, "{result}");
        assert_eq!(calls.iter().any(|m| m["method"] == "capture"), hits == 0);
        let value = &result["payload"]["returnValue"];
        if hits > 0 {
            assert_eq!(value["matches"][0]["ref"], "e1");
            assert_eq!(value["ambiguous"], hits > 1);
        } else {
            assert_eq!(value["width"], 1);
        }
    }
}
