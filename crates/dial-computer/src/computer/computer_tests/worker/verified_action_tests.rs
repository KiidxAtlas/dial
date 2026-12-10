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
