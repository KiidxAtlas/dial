use super::*;
impl Terminal for () {
    fn prevent_completion(&mut self, _: &str) {}
}
impl Terminal for u32 {
    fn prevent_completion(&mut self, _: &str) {}
}

#[test]
fn compaction_retry_requires_changed_history_then_growth_or_overflow() {
    let mut retry = CompactionRetry::default();
    assert!(retry.ready(100, 100));
    let floor = retry.failed_at(100);
    assert_eq!(
        floor,
        100 + crate::config::compaction::SPECULATION_LEAD_MIN_TOKENS
    );
    assert!(!retry.ready(floor, 100));
    retry.history_changed();
    for gate in [&retry, &CompactionRetry::with_floor(Some(floor))] {
        assert!(!gate.ready(floor - 1, floor - 1));
        assert!(gate.ready(floor, floor));
        assert!(gate.ready(101, 100));
    }
    retry.after_rollover();
    assert!(!retry.ready(101, 100));
    retry.history_changed();
    assert!(retry.ready(100, 100));
    assert_eq!(retry.failed_at(u64::MAX), u64::MAX);
    retry.reset();
    assert!(retry.ready(100, 100));
}

fn failing(name: &str) -> ToolCall {
    ToolCall {
        id: "first".into(),
        name: name.into(),
        arguments: serde_json::json!({}),
        malformed_arguments: false,
    }
}

#[test]
fn different_inputs_and_mixed_rounds_reset_repeat_guard() {
    let mut ledger = super::super::turn::progress::ProgressLedger::default();
    for keys in [
        vec![Some([1; 32])],
        vec![Some([2; 32])],
        vec![Some([2; 32]), None],
        vec![Some([2; 32])],
    ] {
        for key in keys {
            ledger.observe_barrier(key);
        }
        assert!(!ledger.repeated_barrier(true));
    }
}

#[test]
fn identical_withheld_rounds_stop_but_siblings_never_multiply_debt() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = Workspace::new(dir.path()).unwrap();
    let call = failing("custom");
    let mut engine = Engine::default();
    let mut first = ToolOutput::err("bad input");
    engine.settle(&workspace, &call, &mut first, Default::default(), |_| false);
    engine.finish_tool_round().unwrap();
    let mut stopped = None;
    for round in 1..=16 {
        for _ in 0..2 {
            let mut withheld = engine.rejection_at(&workspace, &call).unwrap();
            assert!(withheld.execution.retry_barrier);
            engine.settle(&workspace, &call, &mut withheld, Default::default(), |_| {
                false
            });
        }
        if engine.finish_tool_round().is_err() {
            stopped = Some(round);
            break;
        }
    }
    assert_eq!(stopped, Some(2));
}

#[test]
fn first_failure_preserves_the_diagnostic_and_adds_compact_recovery_for_any_tool() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = Workspace::new(dir.path()).unwrap();
    for (name, output) in [
        ("read", ToolOutput::err("missing file: a.rs")),
        (
            "custom-mcp-tool",
            ToolOutput::err("remote service unavailable"),
        ),
        (
            "write",
            ToolOutput::err("partial commit").with_effects(Effects::Unknown),
        ),
    ] {
        let call = failing(name);
        let mut engine = Engine::default();
        let diagnostic = output.text.clone();
        let mut output = output;
        let (_, _, stop) =
            engine.settle(&workspace, &call, &mut output, Default::default(), |_| {
                false
            });
        assert!(output.text.starts_with(&diagnostic));
        assert!(output.text.contains("<dial-notice kind="));
        let uncertain = output.execution.effects == Effects::Unknown;
        assert_eq!(
            output.text.contains("automatic continuation stopped"),
            uncertain
        );
        assert_eq!(stop.is_some(), uncertain);
    }
}

#[test]
fn repeated_failure_keeps_feedback_compact_and_success_resets_the_counter() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = Workspace::new(dir.path()).unwrap();
    let mut engine = Engine::default();
    let mut settle = |name: &str, path: &str, mut output: ToolOutput| {
        let mut call = failing(name);
        call.arguments = serde_json::json!({"path": path});
        engine.settle(&workspace, &call, &mut output, Default::default(), |_| {
            false
        });
        output.text
    };
    let first = settle("read", "a.rs", ToolOutput::err("missing file"));
    assert!(
        first.contains("<dial-notice kind=\"tool_failure\">")
            && first.contains("Correct the cause before retrying"),
        "{first}"
    );
    // Another tool's failure is its own first failure.
    assert!(!settle("grep", "src", ToolOutput::err("bad regex")).contains("times in a row"));
    let second = settle("read", "b.rs", ToolOutput::err("missing file"));
    assert!(
        second.contains("<dial-notice kind=\"tool_failure\">"),
        "{second}"
    );
    assert!(second.contains("2 times in a row"), "{second}");
    let probe = crate::agent::prompts::recovery::REPEATED_DIAGNOSTIC;
    assert!(!first.contains(probe) && second.contains(probe));
    assert!(settle("read", "c.rs", ToolOutput::err("missing")).contains("3 times in a row"));
    // A success of the tool ends its streak.
    settle("read", "c.rs", ToolOutput::ok("1:fn main() {}".into()));
    let again = settle("read", "d.rs", ToolOutput::err("missing file"));
    assert!(!again.contains("times in a row"));
    assert!(!again.contains(probe));
}

#[test]
fn parent_and_worker_settlement_produce_identical_feedback_bytes() {
    // Both roles settle through `Engine`; the same history yields byte-identical feedback, so
    // stored results stay byte-stable across replays and roles.
    let dir = tempfile::tempdir().unwrap();
    let workspace = Workspace::new(dir.path()).unwrap();
    let run = || {
        let mut engine = Engine::default();
        ["edit", "edit", "bash", "edit"]
            .into_iter()
            .map(|name| {
                let mut output = ToolOutput::err("stale anchors");
                engine.settle(
                    &workspace,
                    &failing(name),
                    &mut output,
                    Default::default(),
                    |_| false,
                );
                output.text
            })
            .collect::<Vec<_>>()
    };
    let (parent, worker) = (run(), run());
    assert_eq!(parent, worker);
    assert!(parent[0].contains("<dial-notice kind=\"source_or_call_contract\">"));
    assert!(parent[3].contains("3 times in a row"));
}
#[test]
fn shared_driver_cannot_publish_a_completed_report_after_uncertain_effects() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = Workspace::new(dir.path()).unwrap();
    let call = ToolCall {
        id: "effect".into(),
        name: "write".into(),
        arguments: serde_json::json!({}),
        malformed_arguments: false,
    };
    let mut engine = Engine::default();
    let mut output = ToolOutput::err("execution disappeared").with_effects(Effects::Unknown);
    engine.settle(&workspace, &call, &mut output, Default::default(), |_| {
        false
    });
    let report = engine
        .drive(|_| {
            Ok(Tick::Finished(crate::agent::TurnReport {
                text: "candidate report".into(),
                outcome: crate::agent::TurnOutcome::Completed,
                steps: 1,
                interrupted: false,
                trajectory: None,
            }))
        })
        .unwrap()
        .unwrap();
    assert_eq!(report.outcome, crate::agent::TurnOutcome::Incomplete);
    assert!(report.text.contains("uncertain effects"));
}
#[test]
fn shared_driver_refuses_automatic_retry_after_an_uncertain_effect() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = Workspace::new(dir.path()).unwrap();
    let call = ToolCall {
        id: "effect".into(),
        name: "write".into(),
        arguments: serde_json::json!({}),
        malformed_arguments: false,
    };
    let mut engine = Engine::default();
    let mut cycles = 0;
    let result = engine.drive::<()>(|engine| {
        cycles += 1;
        let mut output = ToolOutput::err("process vanished").with_effects(Effects::Unknown);
        engine.settle(&workspace, &call, &mut output, Default::default(), |_| {
            false
        });
        Ok(Tick::Again)
    });
    assert!(result.is_err());
    assert_eq!(cycles, 1);
}
#[test]
fn productive_driver_has_no_hidden_global_step_limit() {
    let mut engine = Engine::default();
    let mut cycles = 0;
    let result = engine
        .drive(|_| {
            cycles += 1;
            Ok(if cycles == 128 {
                Tick::Finished(cycles)
            } else {
                Tick::Again
            })
        })
        .unwrap();
    assert_eq!(result, Some(128));
}

const LOOP_NOTE: &str = "[Dial: edit loop]";

/// Commits real file contents and settles tool results carrying the controller-owned
/// `changed_paths`, as the transaction owner reports them.
struct Edits {
    dir: tempfile::TempDir,
    workspace: Workspace,
    engine: Engine,
    calls: u32,
}
impl Edits {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let workspace = Workspace::new(dir.path()).unwrap();
        Self {
            dir,
            workspace,
            engine: Engine::default(),
            calls: 0,
        }
    }
    fn path(&self, file: &str) -> std::path::PathBuf {
        self.workspace.root().join(file)
    }
    fn call(&mut self, name: &str, arguments: serde_json::Value) -> ToolCall {
        self.calls += 1;
        ToolCall {
            id: format!("call{}", self.calls),
            name: name.into(),
            arguments,
            malformed_arguments: false,
        }
    }
    /// The call that writes `content` to `file`; equal edits share an identity.
    fn edit_call(&mut self, tool: &str, file: &str, content: &str) -> ToolCall {
        self.call(tool, serde_json::json!({"path": file, "content": content}))
    }
    /// Settled model-facing text and any stop message.
    fn settle(
        &mut self,
        call: &ToolCall,
        changed: Vec<std::path::PathBuf>,
        mut output: ToolOutput,
    ) -> (String, Option<String>) {
        output.execution.changed_paths = changed;
        let stop = self
            .engine
            .settle(
                &self.workspace,
                call,
                &mut output,
                Default::default(),
                |_| false,
            )
            .2;
        (output.text, stop)
    }
    fn write(&self, file: &str, content: &str) {
        std::fs::write(self.path(file), content).unwrap();
    }
    fn commit_as(&mut self, tool: &str, file: &str, content: &str) -> String {
        let call = self.edit_call(tool, file, content);
        assert!(
            self.engine.rejection_at(&self.workspace, &call).is_none(),
            "{tool} {file} {content} was refused"
        );
        self.write(file, content);
        let changed = vec![self.path(file)];
        let (text, stop) =
            self.settle(&call, changed, ToolOutput::ok(format!("applied {content}")));
        assert_eq!(stop, None, "an edit loop never ends the turn");
        text
    }
    fn commit(&mut self, file: &str, content: &str) -> String {
        self.commit_as("edit", file, content)
    }
    /// Index of the commit reported as an edit loop, if any, for one character per version.
    fn sequence(&mut self, file: &str, versions: &str) -> Option<usize> {
        let notes: Vec<bool> = versions
            .chars()
            .map(|version| self.commit(file, &version.to_string()).contains(LOOP_NOTE))
            .collect();
        notes.iter().position(|note| *note)
    }
    fn refused(&mut self, tool: &str, file: &str, content: &str) -> Option<String> {
        let call = self.edit_call(tool, file, content);
        self.engine
            .rejection_at(&self.workspace, &call)
            .map(|output| output.text)
    }
    fn neutral_progress(&mut self) {
        // A successful read and a resolved todo used to clear recovery state.
        let read = self.call("read", serde_json::json!({"path": "other.txt"}));
        let mut output = ToolOutput::ok("1:other".to_owned());
        self.engine.settle(
            &self.workspace,
            &read,
            &mut output,
            Default::default(),
            |_| false,
        );
        let todo = self.call("todo", serde_json::json!({"op": "done"}));
        let mut output = ToolOutput::ok("done".to_owned());
        self.engine.settle(
            &self.workspace,
            &todo,
            &mut output,
            Settlement {
                task_changed: true,
                ..Default::default()
            },
            |_| false,
        );
    }
}

fn completed_report() -> crate::agent::TurnReport {
    crate::agent::TurnReport {
        text: "candidate report".into(),
        outcome: crate::agent::TurnOutcome::Completed,
        steps: 1,
        interrupted: false,
        trajectory: None,
    }
}

#[test]
fn cycling_edits_are_reported_to_the_model_and_the_turn_keeps_going() {
    let mut edits = Edits::new();
    assert_eq!(edits.sequence("Customizer.vue", "ABCDABCDA"), Some(8));
    let mut edits = Edits::new();
    edits.sequence("Customizer.vue", "ABAB");
    let text = edits.commit("Customizer.vue", "A");
    assert!(text.starts_with("applied A"), "{text}");
    for expected in [
        LOOP_NOTE,
        "`Customizer.vue`",
        "undoing each other",
        "turn continues",
        "2 edit call(s)",
        "refused if repeated",
        "continue with the rest of the task",
    ] {
        assert!(text.contains(expected), "{expected}: {text}");
    }
    assert!(edits.engine.pending_refusal().is_none());
    // Automatic continuation and a completed report both remain possible.
    let mut rounds = 0;
    let report = edits
        .engine
        .drive(|_| {
            rounds += 1;
            Ok(if rounds < 3 {
                Tick::Again
            } else {
                Tick::Finished(completed_report())
            })
        })
        .unwrap()
        .unwrap();
    assert_eq!(report.outcome, crate::agent::TurnOutcome::Completed);
}

#[test]
fn loop_edits_are_refused_while_different_edits_files_and_setup_stay_available() {
    let mut edits = Edits::new();
    // `X` is reached once before the loop; only the alternating edits are refused.
    assert_eq!(edits.sequence("a.txt", "XABABA"), Some(5));
    for loop_edit in ["A", "B"] {
        let refusal = edits.refused("edit", "a.txt", loop_edit).unwrap();
        assert!(
            refusal.starts_with("This call was not executed"),
            "{refusal}"
        );
        assert!(refusal.contains("`a.txt`"), "{refusal}");
        assert!(
            refusal.contains("continue with the rest of the task"),
            "{refusal}"
        );
    }
    assert!(edits.refused("edit", "a.txt", "X").is_none());
    assert!(edits.refused("edit", "a.txt", "final").is_none());
    assert!(
        edits.refused("write", "a.txt", "A").is_none(),
        "another tool is another call"
    );
    assert!(edits.refused("edit", "b.txt", "A").is_none());
    let read = edits.call("read", serde_json::json!({"path": "a.txt"}));
    assert!(edits.engine.rejection_at(&edits.workspace, &read).is_none());
    // A different, complete edit lands and the model can carry on editing the file.
    assert!(!edits.commit("a.txt", "final").contains(LOOP_NOTE));
    assert!(!edits.commit("a.txt", "final, refined").contains(LOOP_NOTE));
    assert!(
        edits.refused("edit", "a.txt", "A").is_some(),
        "refusals last for the turn"
    );
}

#[test]
fn one_revert_and_unchanged_receipts_are_not_cycles() {
    let mut edits = Edits::new();
    assert_eq!(edits.sequence("a.txt", "ABA"), None);
    let mut edits = Edits::new();
    // Consecutive identical versions are one visit: A, B, A.
    assert_eq!(edits.sequence("a.txt", "AAABBBAAA"), None);
    assert_eq!(edits.sequence("a.txt", "B"), None);
    assert_eq!(edits.sequence("a.txt", "C"), None);
    assert_eq!(edits.sequence("a.txt", "A"), Some(0));
}

#[test]
fn reverting_to_earlier_content_is_not_progress_but_new_content_is() {
    let mut edits = Edits::new();
    let failing = edits.call("bash", serde_json::json!({"command": "cargo check"}));
    edits.commit("a.txt", "A");
    edits.commit("a.txt", "B");
    edits.engine.arm(&failing, "failed check");
    // Returning to A creates nothing new, so the failed check stays withheld.
    edits.commit("a.txt", "A");
    assert!(
        edits
            .engine
            .rejection_at(&edits.workspace, &failing)
            .is_some()
    );
    edits.commit("a.txt", "A");
    assert!(
        edits
            .engine
            .rejection_at(&edits.workspace, &failing)
            .is_some()
    );
    edits.commit("a.txt", "C");
    assert!(
        edits
            .engine
            .rejection_at(&edits.workspace, &failing)
            .is_none()
    );
    // Deleted or untracked targets still count as real changes.
    edits.engine.arm(&failing, "failed check");
    let delete = edits.call("bash", serde_json::json!({"command": "rm gone.txt"}));
    let missing = edits.path("gone.txt");
    edits.settle(&delete, vec![missing], ToolOutput::ok("removed".to_owned()));
    assert!(
        edits
            .engine
            .rejection_at(&edits.workspace, &failing)
            .is_none()
    );
}

#[test]
fn duplicate_and_aliased_paths_share_one_history() {
    let mut edits = Edits::new();
    let canonical = edits.path("a.txt");
    // On macOS the temp dir is reached through `/var` while the root is `/private/var`.
    let aliases = [
        std::path::PathBuf::from("a.txt"),
        edits.dir.path().join("a.txt"),
        canonical.clone(),
        edits.dir.path().join(".").join("a.txt"),
        std::path::PathBuf::from("./a.txt"),
    ];
    let mut notes = Vec::new();
    for (version, alias) in "ABABA".chars().zip(aliases) {
        let call = edits.edit_call("edit", "a.txt", &version.to_string());
        edits.write("a.txt", &version.to_string());
        let changed = vec![alias.clone(), alias, canonical.clone()];
        let (text, _) = edits.settle(&call, changed, ToolOutput::ok(format!("applied {version}")));
        notes.push(text.matches(LOOP_NOTE).count());
    }
    assert_eq!(notes, [0, 0, 0, 0, 1]);
}

#[test]
fn equal_contents_in_different_files_do_not_share_history() {
    let mut edits = Edits::new();
    for version in ["A", "B", "A"] {
        assert!(!edits.commit("a.txt", version).contains(LOOP_NOTE));
        assert!(!edits.commit("b.txt", version).contains(LOOP_NOTE));
    }
    // The same digest in another file is not a revisit of this one.
    assert!(!edits.commit("c.txt", "A").contains(LOOP_NOTE));
}

#[test]
fn unrelated_success_reads_and_todos_do_not_erase_cycle_history() {
    let mut edits = Edits::new();
    for (index, version) in "ABAB".chars().enumerate() {
        assert!(
            !edits
                .commit("a.txt", &version.to_string())
                .contains(LOOP_NOTE)
        );
        edits.neutral_progress();
        assert!(
            !edits
                .commit("b.txt", &format!("novel {index}"))
                .contains(LOOP_NOTE)
        );
    }
    assert!(edits.commit("a.txt", "A").contains(LOOP_NOTE));
}

#[test]
fn mutation_tool_names_and_post_commit_errors_cannot_bypass_the_cycle_guard() {
    let mut edits = Edits::new();
    for (tool, version) in [
        ("edit", "A"),
        ("write", "B"),
        ("ast_edit", "A"),
        ("lsp", "B"),
    ] {
        assert!(!edits.commit_as(tool, "a.txt", version).contains(LOOP_NOTE));
    }
    // The tool reports a failure after its commit; the committed content is still observed.
    let call = edits.edit_call("write", "a.txt", "A2");
    edits.write("a.txt", "A");
    let path = edits.path("a.txt");
    let (text, stop) = edits.settle(
        &call,
        vec![path],
        ToolOutput::err("formatter failed after the write committed"),
    );
    assert!(text.contains(LOOP_NOTE) && text.contains("a.txt"), "{text}");
    assert_eq!(stop, None);
    for (tool, version) in [
        ("edit", "A"),
        ("write", "B"),
        ("ast_edit", "A"),
        ("lsp", "B"),
    ] {
        assert!(edits.refused(tool, "a.txt", version).is_some(), "{tool}");
    }
}

#[test]
fn unknown_effects_keep_their_stop_over_edit_cycles() {
    let mut edits = Edits::new();
    edits.sequence("a.txt", "ABAB");
    let call = edits.edit_call("edit", "a.txt", "A");
    edits.write("a.txt", "A");
    let path = edits.path("a.txt");
    let (text, stop) = edits.settle(
        &call,
        vec![path],
        ToolOutput::err("execution disappeared").with_effects(Effects::Unknown),
    );
    assert!(stop.unwrap().contains("uncertain effects"));
    assert!(!text.contains(LOOP_NOTE), "{text}");
    assert!(
        edits
            .engine
            .pending_refusal()
            .unwrap()
            .contains("uncertain")
    );
    let report = edits
        .engine
        .drive(|_| Ok(Tick::Finished(completed_report())))
        .unwrap()
        .unwrap();
    assert_eq!(report.outcome, crate::agent::TurnOutcome::Incomplete);
}

#[test]
fn continuing_after_uncertain_effects_is_a_typed_refusal_adapters_can_stop_on() {
    let mut edits = Edits::new();
    let call = edits.edit_call("edit", "a.txt", "A");
    edits.settle(
        &call,
        vec![edits.path("a.txt")],
        ToolOutput::err("execution disappeared").with_effects(Effects::Unknown),
    );
    let error = edits
        .engine
        .drive(|_| Ok(Tick::<crate::agent::TurnReport>::Again))
        .expect_err("an automatic continuation after uncertain effects is refused");
    assert!(
        error.downcast_ref::<UncertainRefusal>().is_some(),
        "{error:#}"
    );
}

#[test]
fn reset_from_new_steering_clears_turn_local_cycle_state() {
    let mut edits = Edits::new();
    assert_eq!(edits.sequence("a.txt", "ABABA"), Some(4));
    edits.engine.transition(RecoveryTransition::Steering);
    assert!(edits.refused("edit", "a.txt", "B").is_none());
    assert_eq!(edits.sequence("a.txt", "BABA"), None);
}

#[test]
fn many_novel_versions_and_loops_stay_bounded() {
    let mut edits = Edits::new();
    for version in 0..300 {
        assert!(
            !edits
                .commit("a.txt", &format!("v{version}"))
                .contains(LOOP_NOTE)
        );
    }
    for file in 0..100 {
        assert!(
            !edits
                .commit(&format!("f{file}.txt"), "x")
                .contains(LOOP_NOTE)
        );
    }
    // Each two-state loop refuses two calls; the refused set stays bounded too.
    for file in 0..40 {
        assert_eq!(edits.sequence(&format!("loop{file}.txt"), "ABABA"), Some(4));
    }
    assert!(edits.engine.pending_refusal().is_none());
    let (files, versions, refused) = edits.engine.cycles.retained();
    assert!(
        files <= 64 && versions <= 16 && refused <= 64,
        "{files} files, {versions} versions, {refused} refused calls"
    );
    assert!(edits.refused("edit", "loop39.txt", "A").is_some());
}

#[test]
fn continuation_retains_cycle_restrictions_but_allows_a_different_approach() {
    let mut edits = Edits::new();
    assert_eq!(edits.sequence("a.txt", "ABABA"), Some(4));
    for reason in [
        RecoveryTransition::AutomaticContinue,
        RecoveryTransition::DirectedContinue,
    ] {
        edits.engine.transition(reason);
        assert!(edits.refused("edit", "a.txt", "B").is_some());
        assert!(edits.refused("write", "a.txt", "final").is_none());
    }
}

#[test]
fn no_recovery_transition_releases_an_uncertain_effect_barrier() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = Workspace::new(dir.path()).unwrap();
    let call = ToolCall {
        id: "uncertain".into(),
        name: "bash".into(),
        arguments: serde_json::json!({"command":"update"}),
        malformed_arguments: false,
    };
    for reason in [
        RecoveryTransition::Steering,
        RecoveryTransition::AutomaticContinue,
        RecoveryTransition::DirectedContinue,
    ] {
        let mut engine = Engine::default();
        let mut output = ToolOutput::err("lost execution").with_effects(Effects::Unknown);
        engine.settle(&workspace, &call, &mut output, Default::default(), |_| {
            false
        });
        engine.transition(reason);
        assert!(engine.pending_refusal().is_some(), "{reason:?}");
        let report = engine
            .drive(|_| Ok(Tick::Finished(completed_report())))
            .unwrap()
            .unwrap();
        assert_eq!(report.outcome, crate::agent::TurnOutcome::Incomplete);
    }
}

#[test]
fn shared_settlement_delivers_cause_specific_advice_without_changing_execution_facts() {
    use crate::runtime::execution::ToolStatus;
    let dir = tempfile::tempdir().unwrap();
    let workspace = Workspace::new(dir.path()).unwrap();
    let call = ToolCall {
        id: "denied".into(),
        name: "bash".into(),
        arguments: serde_json::json!({"command":"cargo test"}),
        malformed_arguments: false,
    };
    let mut engine = Engine::default();
    let mut output = ToolOutput::err("denied by policy")
        .with_status(ToolStatus::Blocked)
        .with_effects(Effects::None);
    let facts = output.execution.clone();
    let (_, _, stop) = engine.settle(&workspace, &call, &mut output, Default::default(), |_| {
        false
    });
    assert!(stop.is_none());
    assert_eq!(output.execution, facts);
    assert!(output.is_error);
    assert!(output.text.contains("permission_or_policy"));
    assert!(output.text.starts_with("denied by policy"));
}

/// A Blocked result the controller attributes to the call's own arguments (missing required
/// argument, unknown tool) is a fixable mistake: it asks for corrected arguments, not deference
/// to a boundary.
#[test]
fn a_blocked_call_contract_failure_asks_for_corrected_arguments() {
    use crate::runtime::execution::ToolStatus;
    let dir = tempfile::tempdir().unwrap();
    let workspace = Workspace::new(dir.path()).unwrap();
    let call = ToolCall {
        id: "contract".into(),
        name: "edit".into(),
        arguments: serde_json::json!({"old_string":"a","new_string":"b"}),
        malformed_arguments: false,
    };
    let mut engine = Engine::default();
    let mut output = ToolOutput::err("invalid tool call: missing required argument `path`")
        .with_status(ToolStatus::Blocked)
        .with_effects(Effects::None);
    let facts = output.execution.clone();
    let (_, _, stop) = engine.settle(
        &workspace,
        &call,
        &mut output,
        Settlement {
            contract_failed: true,
            ..Default::default()
        },
        |_| false,
    );
    assert!(stop.is_none());
    assert_eq!(output.execution, facts, "only guidance changes");
    assert!(output.text.contains("call_contract"), "{}", output.text);
    assert!(output.text.contains("Fix the arguments"), "{}", output.text);
    assert!(
        !output.text.contains("permission_or_policy"),
        "{}",
        output.text
    );
    assert!(
        !output.text.contains("do not retry or bypass"),
        "{}",
        output.text
    );
}

#[test]
fn first_failure_blocks_normalized_retries_but_not_corrected_calls_or_diagnostics() {
    let mut edits = Edits::new();
    let call = edits.call(
        "bash",
        serde_json::json!({"command":"cargo test", "timeout": 10}),
    );
    edits.settle(&call, vec![], ToolOutput::err("assertion failed"));
    let retry = edits.call(
        "bash",
        serde_json::json!({"command":"cargo test", "timeout": 60, "__intent":"try again"}),
    );
    assert!(
        edits
            .engine
            .rejection_at(&edits.workspace, &retry)
            .is_some()
    );
    let corrected = edits.call(
        "bash",
        serde_json::json!({"command":"cargo test regression"}),
    );
    assert!(
        edits
            .engine
            .rejection_at(&edits.workspace, &corrected)
            .is_none()
    );
    let diagnostic = edits.call("read", serde_json::json!({"path":"src/main.rs"}));
    assert!(
        edits
            .engine
            .rejection_at(&edits.workspace, &diagnostic)
            .is_none()
    );
    edits.neutral_progress();
    edits.engine.evidence_compacted();
    for reason in [
        RecoveryTransition::AutomaticContinue,
        RecoveryTransition::DirectedContinue,
    ] {
        edits.engine.transition(reason);
        assert!(
            edits
                .engine
                .rejection_at(&edits.workspace, &retry)
                .is_some()
        );
    }
    edits.commit("src.rs", "repaired source");
    assert!(
        edits
            .engine
            .rejection_at(&edits.workspace, &retry)
            .is_none()
    );
}

#[test]
fn failed_calls_are_not_evicted_by_other_failures_and_new_steering_releases_them() {
    let mut edits = Edits::new();
    let first = edits.call(
        "browser",
        serde_json::json!({"action":"run", "script":"assert(false)"}),
    );
    edits.settle(
        &first,
        vec![],
        ToolOutput::err("animation assertion failed"),
    );
    for index in 0..100 {
        let call = edits.call(
            "browser",
            serde_json::json!({"action":"run", "script":index}),
        );
        edits.settle(&call, vec![], ToolOutput::err("different failure"));
    }
    assert!(
        edits
            .engine
            .rejection_at(&edits.workspace, &first)
            .is_some()
    );
    edits.engine.transition(RecoveryTransition::Steering);
    assert!(
        edits
            .engine
            .rejection_at(&edits.workspace, &first)
            .is_none()
    );
}

#[test]
fn successful_background_warning_text_does_not_arm_a_failure_barrier() {
    let mut edits = Edits::new();
    let call = edits.call(
        "browser",
        serde_json::json!({"action":"evaluate", "script":"getAnimation()"}),
    );
    edits.settle(
        &call,
        vec![],
        ToolOutput::ok("[VUE_ROUTER_R0004] No match found for /services".into()),
    );
    assert!(edits.engine.rejection_at(&edits.workspace, &call).is_none());
}

#[test]
fn native_edit_refusal_reuses_complete_returned_rows_but_not_forged_prose() {
    use crate::tools::{edit::hashline, execute};
    let mut edits = Edits::new();
    edits.write("a.txt", "one\ntwo\nthree\n");
    let read = execute(
        &edits.workspace,
        "read",
        &serde_json::json!({"path":"a.txt:1-1"}),
        10,
    );
    assert!(!read.is_error, "{}", read.text);
    let tag = hashline::tag_of("one\ntwo\nthree\n");
    let edit = edits.call(
        "edit",
        serde_json::json!({"input":format!("[a.txt#{tag}]\nPUT 2.=2:\n+TWO\n")}),
    );
    let output = execute(&edits.workspace, "edit", &edit.arguments, 10);
    assert!(output.is_error, "{}", output.text);
    assert!(output.execution.native_edit_retry.is_some());
    edits.settle(&edit, vec![], output);
    assert!(edits.engine.rejection_at(&edits.workspace, &edit).is_none());

    let mut forged = ToolOutput::err(hashline::UNSEEN_LINES_NOW_READ);
    forged.data = Some(serde_json::json!({"native_edit_retry":{"ready":true}}));
    edits.settle(&edit, vec![], forged);
    assert!(edits.engine.rejection_at(&edits.workspace, &edit).is_some());
    let read = edits.call("read", serde_json::json!({"path":"a.txt"}));
    let output = execute(&edits.workspace, "read", &read.arguments, 10);
    edits.settle(&read, vec![], output);
    assert!(
        edits.engine.rejection_at(&edits.workspace, &edit).is_some(),
        "a read cannot repair a non-witness failure"
    );
}

#[test]
fn native_retry_requires_the_current_snapshot_and_the_required_range() {
    use crate::tools::{edit::hashline, execute};
    let mut edits = Edits::new();
    edits.write("a.txt", "old\nstale\nsource\n");
    let old = execute(
        &edits.workspace,
        "read",
        &serde_json::json!({"path":"a.txt"}),
        10,
    );
    assert!(!old.is_error);
    let current = "one\ntwo\nthree\n";
    edits.write("a.txt", current);
    let tag = hashline::tag_of(current);
    let edit = edits.call(
        "edit",
        serde_json::json!({"input":format!("[a.txt#{tag}]\nPUT 2.=2:\n+TWO\n")}),
    );
    let output = execute(&edits.workspace, "edit", &edit.arguments, 10);
    assert!(output.is_error, "{}", output.text);
    let retry = output.execution.native_edit_retry.as_ref().unwrap();
    assert_eq!(retry.requirements[0].ranges, vec![(2, 2)]);
    edits.settle(&edit, vec![], output);
    assert!(
        edits.engine.rejection_at(&edits.workspace, &edit).is_some(),
        "old complete snapshot is not current evidence"
    );
    for path in ["a.txt:1-1", "a.txt:3-3"] {
        let read = edits.call("read", serde_json::json!({"path":path}));
        let output = execute(&edits.workspace, "read", &read.arguments, 10);
        assert!(!output.is_error, "{}", output.text);
        edits.settle(&read, vec![], output);
        assert!(
            edits.engine.rejection_at(&edits.workspace, &edit).is_some(),
            "wrong range {path}"
        );
    }
    let read = edits.call("read", serde_json::json!({"path":"a.txt:2-2"}));
    let output = execute(&edits.workspace, "read", &read.arguments, 10);
    edits.settle(&read, vec![], output);
    assert!(edits.engine.rejection_at(&edits.workspace, &edit).is_none());
    let applied = execute(&edits.workspace, "edit", &edit.arguments, 10);
    assert!(!applied.is_error, "{}", applied.text);
    assert_eq!(
        std::fs::read_to_string(edits.path("a.txt")).unwrap(),
        "one\nTWO\nthree\n"
    );
}

#[test]
fn clipped_native_previews_require_complete_rows_for_every_file() {
    use crate::tools::{edit::hashline, execute};
    let mut edits = Edits::new();
    let current = format!("one\n{}\nthree\n", "x".repeat(300));
    for file in ["a.txt", "b.txt"] {
        edits.write(file, &current);
        let read = execute(
            &edits.workspace,
            "read",
            &serde_json::json!({"path":format!("{file}:1-1")}),
            10,
        );
        assert!(!read.is_error);
    }
    let tag = hashline::tag_of(&current);
    let edit = edits.call("edit", serde_json::json!({"input":format!("[a.txt#{tag}]\nPUT 2.=2:\n+TWO\n[b.txt#{tag}]\nPUT 2.=2:\n+TWO\n")}));
    let output = execute(&edits.workspace, "edit", &edit.arguments, 10);
    assert!(output.is_error);
    assert_eq!(
        output
            .execution
            .native_edit_retry
            .as_ref()
            .unwrap()
            .requirements
            .len(),
        2
    );
    edits.settle(&edit, vec![], output);
    assert!(
        edits.engine.rejection_at(&edits.workspace, &edit).is_some(),
        "clipped rows do not count"
    );
    for (path, blocked) in [
        ("a.txt:2-2", true),
        ("b.txt:1-1", true),
        ("b.txt:2-2", false),
    ] {
        let read = edits.call("read", serde_json::json!({"path":path}));
        let output = execute(&edits.workspace, "read", &read.arguments, 10);
        edits.settle(&read, vec![], output);
        assert_eq!(
            edits.engine.rejection_at(&edits.workspace, &edit).is_some(),
            blocked,
            "{path}"
        );
    }
}

#[test]
fn native_whole_write_retry_requires_every_source_row() {
    use crate::tools::execute;
    let mut edits = Edits::new();
    let current = "row\n".repeat(201);
    edits.write("a.txt", &current);
    let write = edits.call(
        "write",
        serde_json::json!({"path":"a.txt", "content":"replacement\n"}),
    );
    let output = execute(&edits.workspace, "write", &write.arguments, 10);
    assert!(output.is_error);
    assert_eq!(
        output
            .execution
            .native_edit_retry
            .as_ref()
            .unwrap()
            .requirements[0]
            .ranges,
        vec![(1, 201)]
    );
    edits.settle(&write, vec![], output);
    for (path, blocked) in [("a.txt:1-200", true), ("a.txt:201-201", false)] {
        let read = edits.call("read", serde_json::json!({"path":path}));
        let output = execute(&edits.workspace, "read", &read.arguments, 10);
        edits.settle(&read, vec![], output);
        assert_eq!(
            edits
                .engine
                .rejection_at(&edits.workspace, &write)
                .is_some(),
            blocked,
            "{path}"
        );
    }
}

#[test]
fn metadata_only_notebook_refusal_releases_after_current_projection_read() {
    use crate::tools::execute;
    let mut edits = Edits::new();
    let mut notebook = serde_json::json!({
        "nbformat":4,"nbformat_minor":5,"metadata":{},
        "cells":[{"id":"cell-a","cell_type":"code","metadata":{},"source":["x = 1\n"],
            "execution_count":null,"outputs":[]}]
    });
    edits.write("a.ipynb", &notebook.to_string());
    let read = execute(
        &edits.workspace,
        "read",
        &serde_json::json!({"path":"a.ipynb"}),
        20,
    );
    assert!(!read.is_error, "{}", read.text);
    let header = read
        .text
        .lines()
        .find(|line| line.starts_with("[a.ipynb#"))
        .unwrap();
    notebook["metadata"] = serde_json::json!({"changed":true});
    edits.write("a.ipynb", &notebook.to_string());
    let edit = edits.call(
        "edit",
        serde_json::json!({"input":format!("{header}\nPUT 2.=2:\n+x = 2\n")}),
    );
    let output = execute(&edits.workspace, "edit", &edit.arguments, 20);
    assert!(output.is_error, "{}", output.text);
    assert!(output.execution.native_edit_retry.is_some());
    edits.settle(&edit, vec![], output);
    assert!(edits.engine.rejection_at(&edits.workspace, &edit).is_some());
    let read = edits.call("read", serde_json::json!({"path":"a.ipynb:1-2"}));
    let output = execute(&edits.workspace, "read", &read.arguments, 20);
    assert!(!output.is_error, "{}", output.text);
    edits.settle(&read, vec![], output);
    assert!(edits.engine.rejection_at(&edits.workspace, &edit).is_none());
    let output = execute(&edits.workspace, "edit", &edit.arguments, 20);
    assert!(!output.is_error, "{}", output.text);
    let changed: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(edits.path("a.ipynb")).unwrap()).unwrap();
    assert_eq!(changed["metadata"], notebook["metadata"]);
    assert_eq!(
        changed["cells"][0]["source"],
        serde_json::json!(["x = 2\n"])
    );
}

#[test]
fn anchor_free_moves_require_a_current_native_snapshot_after_store_loss() {
    use crate::tools::{edit::hashline, execute};
    for original in ["one\ntwo\n", ""] {
        let mut edits = Edits::new();
        edits.write("a.txt", original);
        let tag = hashline::tag_of(original);
        let edit = edits.call(
            "edit",
            serde_json::json!({"input":format!("[a.txt#{tag}]\nMV b.txt\n")}),
        );
        let output = execute(&edits.workspace, "edit", &edit.arguments, 20);
        assert!(output.is_error, "{}", output.text);
        let retry = output.execution.native_edit_retry.as_ref().unwrap();
        assert!(retry.requirements[0].ranges.is_empty());
        edits.settle(&edit, vec![], output);
        assert!(edits.engine.rejection_at(&edits.workspace, &edit).is_some());
        let read = edits.call("read", serde_json::json!({"path":"a.txt"}));
        let output = execute(&edits.workspace, "read", &read.arguments, 20);
        assert!(!output.is_error, "{}", output.text);
        edits.settle(&read, vec![], output);
        assert!(edits.engine.rejection_at(&edits.workspace, &edit).is_none());
        let output = execute(&edits.workspace, "edit", &edit.arguments, 20);
        assert!(!output.is_error, "{}", output.text);
        assert!(!edits.path("a.txt").exists());
        assert_eq!(
            std::fs::read_to_string(edits.path("b.txt")).unwrap(),
            original
        );
    }
}

#[test]
fn a_failed_shell_command_may_rerun_after_another_session_changes_the_tree() {
    let mut edits = Edits::new();
    let root = edits.workspace.root().to_path_buf();
    let git = |args: &[&str]| {
        let status = std::process::Command::new("git")
            .args(args)
            .current_dir(&root)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .status()
            .unwrap();
        assert!(status.success());
    };
    git(&["init", "-q"]);
    std::fs::write(root.join("lib.rs"), "broken {\n").unwrap();
    git(&["add", "."]);
    git(&["commit", "-qm", "init"]);
    let build = edits.call("bash", serde_json::json!({"command": "cargo check"}));
    edits.settle(&build, vec![], ToolOutput::err("error: unclosed delimiter"));
    assert!(
        edits
            .engine
            .rejection_at(&edits.workspace, &build)
            .is_some(),
        "an unchanged tree keeps the barrier"
    );
    // Another session repairs the file; this session made no edit of its own.
    std::fs::write(root.join("lib.rs"), "fn ok() {}\n").unwrap();
    assert!(
        edits
            .engine
            .rejection_at(&edits.workspace, &build)
            .is_none()
    );
    // Non-shell failures keep the barrier regardless of the tree.
    let read = edits.call("read", serde_json::json!({"path": "missing.rs"}));
    edits.settle(&read, vec![], ToolOutput::err("missing file"));
    std::fs::write(root.join("lib.rs"), "fn other() {}\n").unwrap();
    assert!(edits.engine.rejection_at(&edits.workspace, &read).is_some());
}

#[test]
fn a_post_commit_failure_does_not_release_the_failed_operation() {
    let mut edits = Edits::new();
    let check = edits.call("bash", serde_json::json!({"command":"cargo test"}));
    edits.settle(&check, vec![], ToolOutput::err("assertion failed"));
    let edit = edits.edit_call("edit", "src.rs", "repaired source");
    edits.write("src.rs", "repaired source");
    edits.settle(
        &edit,
        vec![edits.path("src.rs")],
        ToolOutput::err("formatter failed"),
    );
    assert!(
        edits
            .engine
            .rejection_at(&edits.workspace, &check)
            .is_some()
    );
    assert!(edits.engine.rejection_at(&edits.workspace, &edit).is_some());
}

#[test]
fn unrelated_committed_edits_keep_failed_file_barriers_until_their_own_file_changes() {
    let mut edits = Edits::new();
    edits.write("a.rs", "one\n");
    edits.write("b.rs", "two\n");
    let read = edits.call("read", serde_json::json!({"path": "a.rs"}));
    edits.settle(&read, vec![], ToolOutput::err("boom"));
    let edit = edits.call(
        "edit",
        serde_json::json!({"input":"[a.rs#ABCD]\nPUT 1.=1:\n+uno\n"}),
    );
    edits.settle(&edit, vec![], ToolOutput::err("anchor mismatch"));
    assert!(barred(&mut edits, &read));
    assert!(barred(&mut edits, &edit));
    edits.commit("b.rs", "three");
    assert!(
        barred(&mut edits, &read),
        "a change to another file does not repair this read"
    );
    assert!(
        barred(&mut edits, &edit),
        "a change to another file does not repair this edit"
    );
    edits.commit("a.rs", "four");
    assert!(!barred(&mut edits, &read));
    assert!(!barred(&mut edits, &edit));
}

#[test]
fn an_access_barrier_survives_unrelated_commits_until_its_grant() {
    let outside = tempfile::tempdir().unwrap();
    let base = outside.path().join("notes.md").display().to_string();
    let mut edits = Edits::new();
    edits.write("a.rs", "one\n");
    let error = edits
        .workspace
        .resolve(&base)
        .expect_err("outside the workspace");
    let read = read_of(&mut edits, &base, "");
    edits.settle(&read, vec![], ToolOutput::err(error));
    edits.commit("a.rs", "two");
    assert!(
        barred(&mut edits, &read),
        "a committed edit elsewhere is not access evidence"
    );
    assert!(edits.workspace.add_root(outside.path()).unwrap());
    let grant = grant_of(&mut edits, outside.path());
    edits.settle(
        &grant,
        vec![],
        ToolOutput::ok("Added the directory. Retry the original tool.".into()),
    );
    assert!(!barred(&mut edits, &read));
}

#[test]
fn a_job_lifecycle_change_releases_only_failures_that_named_that_job() {
    let mut edits = Edits::new();
    let wait = edits.call(
        "bg",
        serde_json::json!({"action":"wait","name":"small6","timeout":300}),
    );
    let other = edits.call("bg", serde_json::json!({"action":"output","name":"other"}));
    for call in [&wait, &other] {
        edits.settle(call, vec![], ToolOutput::err("no background process named"));
        assert!(barred(&mut edits, call));
    }
    // A failed start and an observation change no job state.
    let failed_start = edits.call(
        "bg",
        serde_json::json!({"action":"start","name":"small6","command":"x","lifetime":60}),
    );
    edits.settle(&failed_start, vec![], ToolOutput::err("refused"));
    let list = edits.call("bg", serde_json::json!({"action":"list"}));
    edits.settle(&list, vec![], ToolOutput::ok("no jobs".into()));
    assert!(barred(&mut edits, &wait));

    let start = edits.call(
        "bg",
        serde_json::json!({"action":"start","name":"small6","command":"x"}),
    );
    let mut started = ToolOutput::ok("started small6 (pid 1)".into());
    started.data = Some(serde_json::json!({"job":{"name":"small6"}}));
    edits.settle(&start, vec![], started);
    assert!(!barred(&mut edits, &wait), "the job now exists");
    assert!(
        !barred(&mut edits, &failed_start),
        "the start's own job changed"
    );
    assert!(barred(&mut edits, &other), "another job is unaffected");

    let kill_all = edits.call("bg", serde_json::json!({"action":"kill","all":true}));
    edits.settle(&kill_all, vec![], ToolOutput::ok("killed 1 job".into()));
    assert!(!barred(&mut edits, &other));
}

#[test]
fn a_later_success_on_the_same_browser_releases_its_blocked_click() {
    let mut edits = Edits::new();
    let click = edits.call(
        "mcp__dial_desktop__browser_click",
        serde_json::json!({"selector":"b"}),
    );
    let other = edits.call(
        "mcp__playwright__browser_click",
        serde_json::json!({"target":"b"}),
    );
    for call in [&click, &other] {
        edits.settle(call, vec![], ToolOutput::err("covers its center"));
        assert!(barred(&mut edits, call));
    }
    let snapshot = edits.call("mcp__dial_desktop__browser_snapshot", serde_json::json!({}));
    edits.settle(&snapshot, vec![], ToolOutput::ok("page".into()));
    assert!(!barred(&mut edits, &click), "the page may have changed");
    assert!(
        barred(&mut edits, &other),
        "a different browser saw nothing new"
    );
}

#[test]
fn a_started_server_releases_refused_requests_but_not_file_job_or_access_barriers() {
    let mut edits = Edits::new();
    let browse = edits.call(
        "browser",
        serde_json::json!({"action":"open","url":"http://localhost:3519/"}),
    );
    let curl = edits.call(
        "bash",
        serde_json::json!({"command":"curl -sf http://localhost:3519/"}),
    );
    let read = edits.call("read", serde_json::json!({"path": "missing.rs"}));
    let other_job = edits.call("bg", serde_json::json!({"action":"output","name":"other"}));
    for (call, error) in [
        (
            &browse,
            "browser guarded HTTP request: io: Connection refused (os error 61)",
        ),
        (&curl, "curl: (7) Failed to connect to localhost port 3519"),
        (&read, "missing file"),
        (&other_job, "no background process named"),
    ] {
        edits.settle(call, vec![], ToolOutput::err(error));
        assert!(barred(&mut edits, call), "{error}");
    }
    let failed_start = edits.call(
        "bg",
        serde_json::json!({"action":"start","name":"prod","command":"bad"}),
    );
    edits.settle(&failed_start, vec![], ToolOutput::err("refused"));
    assert!(
        barred(&mut edits, &browse),
        "a failed start changes nothing"
    );

    let start = edits.call(
        "bg",
        serde_json::json!({"action":"start","name":"prod","command":"PORT=3519 node .output/server/index.mjs"}),
    );
    let mut started = ToolOutput::ok("started prod (pid 1)".into());
    started.data = Some(serde_json::json!({"job":{"name":"prod"}}));
    edits.settle(&start, vec![], started);
    assert!(!barred(&mut edits, &browse), "the server may now answer");
    assert!(!barred(&mut edits, &curl), "the server may now answer");
    assert!(barred(&mut edits, &read), "a missing file is still missing");
    assert!(barred(&mut edits, &other_job), "another job is unaffected");
}

#[test]
fn nonexecuted_refusals_do_not_poison_an_otherwise_valid_retry() {
    use crate::runtime::execution::ToolStatus;
    for status in [ToolStatus::Blocked, ToolStatus::Skipped] {
        let mut edits = Edits::new();
        let call = edits.call("retry_probe", serde_json::json!({"fixed":false}));
        edits.settle(
            &call,
            vec![],
            ToolOutput::err("schema is available next round")
                .with_status(status)
                .with_effects(Effects::None),
        );
        assert!(
            edits.engine.rejection_at(&edits.workspace, &call).is_none(),
            "{status:?}"
        );
        assert!(edits.engine.failed_calls().is_empty());
    }
}

/// Whether the engine withholds the identical retry of `call` right now.
fn barred(edits: &mut Edits, call: &ToolCall) -> bool {
    edits.engine.rejection_at(&edits.workspace, call).is_some()
}

/// A read of `base`, optionally with a read selector. Path resolution sees only the bare path.
fn read_of(edits: &mut Edits, base: &str, selector: &str) -> ToolCall {
    edits.call(
        "read",
        serde_json::json!({"path": format!("{base}{selector}")}),
    )
}

/// A grant request for `dir`, as the model would issue it.
fn grant_of(edits: &mut Edits, dir: &std::path::Path) -> ToolCall {
    edits.call(
        "request_directory",
        serde_json::json!({"path": dir.display().to_string(), "reason": "read notes"}),
    )
}

#[test]
fn a_granted_directory_releases_the_failed_outside_read_for_an_identical_retry() {
    let outside = tempfile::tempdir().unwrap();
    let base = outside.path().join("notes.md").display().to_string();
    for selector in ["", ":1-2"] {
        let mut edits = Edits::new();
        let error = edits
            .workspace
            .resolve(&base)
            .expect_err("outside the workspace");
        let read = read_of(&mut edits, &base, selector);
        edits.settle(&read, vec![], ToolOutput::err(error));
        assert!(barred(&mut edits, &read), "{selector}");
        assert!(
            edits.engine.barriers.has_access_barriers(),
            "access error was not tracked for {selector}"
        );
        let grant = grant_of(&mut edits, outside.path());
        // The root is what authorizes the read; the grant's success text alone is not authority.
        assert!(edits.workspace.add_root(outside.path()).unwrap());
        edits.settle(
            &grant,
            vec![],
            ToolOutput::ok("Added the directory. Retry the original tool.".into()),
        );
        edits
            .workspace
            .resolve(&base)
            .expect("granted directory resolves");
        let retry = read_of(&mut edits, &base, selector);
        let rejection = edits.engine.rejection_at(&edits.workspace, &retry);
        assert!(rejection.is_none(), "{selector}: {rejection:?}");
    }
}

#[test]
fn a_failed_directory_grant_does_not_release_the_outside_read() {
    use crate::runtime::execution::ToolStatus;
    let outside = tempfile::tempdir().unwrap();
    let base = outside.path().join("notes.md").display().to_string();
    let mut edits = Edits::new();
    let error = edits
        .workspace
        .resolve(&base)
        .expect_err("outside the workspace");
    let read = read_of(&mut edits, &base, "");
    edits.settle(&read, vec![], ToolOutput::err(error));
    let grant = grant_of(&mut edits, outside.path());
    edits.settle(
        &grant,
        vec![],
        ToolOutput::err("directory access denied")
            .with_status(ToolStatus::Blocked)
            .with_effects(Effects::None),
    );
    edits
        .workspace
        .resolve(&base)
        .expect_err("no root was attached");
    assert!(barred(&mut edits, &read));
}

#[test]
fn an_ordinary_failed_read_inside_a_granted_directory_stays_barred() {
    let outside = tempfile::tempdir().unwrap();
    let base = outside.path().join("missing.md").display().to_string();
    let mut edits = Edits::new();
    assert!(edits.workspace.add_root(outside.path()).unwrap());
    for selector in ["", ":1-2"] {
        edits
            .workspace
            .resolve(&base)
            .expect("inside the granted root");
        let read = read_of(&mut edits, &base, selector);
        edits.settle(&read, vec![], ToolOutput::err("missing file: missing.md"));
        assert!(barred(&mut edits, &read), "{selector}");
        // A repeated grant of a directory already attached is not new evidence for this read.
        let grant = grant_of(&mut edits, outside.path());
        edits.settle(
            &grant,
            vec![],
            ToolOutput::ok("Added the directory. Retry the original tool.".into()),
        );
        assert!(barred(&mut edits, &read), "{selector}");
    }
}

#[test]
fn a_successful_grant_that_does_not_cover_the_read_is_not_authority() {
    let outside = tempfile::tempdir().unwrap();
    let base = outside.path().join("notes.md").display().to_string();
    let mut edits = Edits::new();
    let error = edits
        .workspace
        .resolve(&base)
        .expect_err("outside the workspace");
    let read = read_of(&mut edits, &base, ":1-2");
    edits.settle(&read, vec![], ToolOutput::err(error));
    let check = edits.call("bash", serde_json::json!({"command": "cargo test"}));
    edits.settle(&check, vec![], ToolOutput::err("assertion failed"));
    // An ok grant with no root attached authorizes nothing.
    let grant = grant_of(&mut edits, outside.path());
    edits.settle(
        &grant,
        vec![],
        ToolOutput::ok("Added the directory. Retry the original tool.".into()),
    );
    edits
        .workspace
        .resolve(&base)
        .expect_err("a successful result alone is not authority");
    assert!(barred(&mut edits, &read));
    // A root for a different directory leaves this read outside and barred.
    let other = tempfile::tempdir().unwrap();
    assert!(edits.workspace.add_root(other.path()).unwrap());
    let other_grant = grant_of(&mut edits, other.path());
    edits.settle(
        &other_grant,
        vec![],
        ToolOutput::ok("Added the directory. Retry the original tool.".into()),
    );
    edits
        .workspace
        .resolve(&base)
        .expect_err("another root does not cover the read");
    assert!(barred(&mut edits, &read));
    assert!(
        barred(&mut edits, &check),
        "an unrelated failure stays barred through grants"
    );
}

/// Primary root plus an ordinary attached root holding protected Dial storage (`private/`).
/// Returns the edits, the protected storage dir and the nested sensitive directory.
fn protected_storage() -> (
    Edits,
    tempfile::TempDir,
    std::path::PathBuf,
    std::path::PathBuf,
) {
    let outside = tempfile::tempdir().unwrap();
    let private = outside.path().join("private");
    let sessions = private.join("sessions");
    std::fs::create_dir_all(&sessions).unwrap();
    let mut edits = Edits::new();
    assert!(edits.workspace.add_root(outside.path()).unwrap());
    edits.workspace = edits
        .workspace
        .clone()
        .with_protected_paths(std::slice::from_ref(&private));
    (edits, outside, private, sessions)
}

fn sensitive_grant_of(edits: &mut Edits, dir: &std::path::Path) -> ToolCall {
    edits.call(
        "request_directory",
        serde_json::json!({"path": dir.display().to_string(), "reason": "session notes", "sensitive": true}),
    )
}

#[test]
fn a_sensitive_grant_admits_the_protected_read_and_releases_its_barrier() {
    let (mut edits, _outside, _private, sessions) = protected_storage();
    let base = sessions.join("notes.md").display().to_string();
    let error = edits
        .workspace
        .resolve(&base)
        .expect_err("protected storage is refused");
    assert!(error.contains("enters protected Dial storage"), "{error}");
    let read = read_of(&mut edits, &base, "");
    edits.settle(&read, vec![], ToolOutput::err(error));
    assert!(barred(&mut edits, &read));
    // The human-approved canonical directory is what the agent grants; the engine only observes
    // the successful result and releases the barrier when the target now resolves.
    let canonical = edits.workspace.directory_request(&sessions, true).unwrap();
    let grant = sensitive_grant_of(&mut edits, &sessions);
    edits
        .workspace
        .grant_sensitive_directory(&canonical)
        .unwrap();
    edits.settle(
        &grant,
        vec![],
        ToolOutput::ok("Added the directory. Sensitive native-file access granted.".into()),
    );
    edits
        .workspace
        .resolve(&base)
        .expect("the sensitive grant admits the target");
    let retry = read_of(&mut edits, &base, "");
    assert!(!barred(&mut edits, &retry));
    // Second rejection checkpoint: the released retry fails again, so the barrier re-arms.
    edits.settle(&retry, vec![], ToolOutput::err("missing file: notes.md"));
    assert!(barred(&mut edits, &retry));
}

#[test]
fn a_normal_root_for_protected_storage_stays_protected_and_keeps_the_barrier() {
    let (mut edits, _outside, _private, sessions) = protected_storage();
    let base = sessions.join("notes.md").display().to_string();
    let error = edits
        .workspace
        .resolve(&base)
        .expect_err("protected storage is refused");
    let read = read_of(&mut edits, &base, "");
    edits.settle(&read, vec![], ToolOutput::err(error));
    // An ordinary (non-sensitive) root attaches the directory but never unlocks protected storage.
    let grant = grant_of(&mut edits, &sessions);
    assert!(edits.workspace.add_root(&sessions).unwrap());
    edits.settle(
        &grant,
        vec![],
        ToolOutput::ok("Added the directory. Normal tool approvals remain.".into()),
    );
    let error = edits
        .workspace
        .resolve(&base)
        .expect_err("an ordinary root does not unlock protected storage");
    assert!(error.contains("enters protected Dial storage"), "{error}");
    assert!(barred(&mut edits, &read));
}

#[test]
fn a_sensitive_request_outside_protected_storage_is_refused_and_releases_nothing() {
    use crate::runtime::execution::ToolStatus;
    let (mut edits, outside, _private, sessions) = protected_storage();
    let base = sessions.join("notes.md").display().to_string();
    let error = edits
        .workspace
        .resolve(&base)
        .expect_err("protected storage is refused");
    let read = read_of(&mut edits, &base, "");
    edits.settle(&read, vec![], ToolOutput::err(error));
    // An ancestor of protected storage and an unrelated sibling are not sensitive targets.
    assert!(
        edits
            .workspace
            .directory_request(outside.path(), true)
            .is_err()
    );
    let sibling = outside.path().join("elsewhere");
    std::fs::create_dir(&sibling).unwrap();
    assert!(edits.workspace.directory_request(&sibling, true).is_err());
    let grant = sensitive_grant_of(&mut edits, &sibling);
    edits.settle(
        &grant,
        vec![],
        ToolOutput::err("sensitive access must name a directory inside protected Dial storage")
            .with_status(ToolStatus::Blocked)
            .with_effects(Effects::None),
    );
    assert!(barred(&mut edits, &read));
    assert!(edits.workspace.resolve(&base).is_err());
}

#[test]
fn productive_rounds_aggregate_batches_without_bookkeeping_forgiving_failure() {
    for batch in [1, 8] {
        let mut edits = Edits::new();
        for index in 0..batch {
            let call = edits.call(
                "read",
                serde_json::json!({"path": format!("missing{index}")}),
            );
            edits.settle(&call, vec![], ToolOutput::err("missing file"));
            let todo = edits.call("todo", serde_json::json!({"op": "done"}));
            edits.engine.settle(
                &edits.workspace,
                &todo,
                &mut ToolOutput::ok(format!("completed item {index}")),
                Settlement {
                    task_changed: true,
                    ..Default::default()
                },
                |_| false,
            );
        }
        assert_eq!(edits.engine.take_round_progress(), RoundProgress::Stalled);
        assert_eq!(edits.engine.take_round_progress(), RoundProgress::Neutral);
        let todo = edits.call(
            "todo",
            serde_json::json!({"op": "state_update", "state": {"goal": "ship"}}),
        );
        edits.settle(&todo, vec![], ToolOutput::ok("updated task claims".into()));
        assert_eq!(edits.engine.take_round_progress(), RoundProgress::Neutral);
    }
}

#[test]
fn productive_rounds_accept_new_observations_not_replayed_or_compacted_receipts() {
    for name in ["read", "dep_source", "web_search"] {
        let mut edits = Edits::new();
        for (text, expected) in [
            ("first finding", RoundProgress::Productive),
            ("first finding", RoundProgress::Stalled),
            ("a new finding", RoundProgress::Productive),
        ] {
            let call = edits.call(name, serde_json::json!({"path": "source"}));
            edits.settle(&call, vec![], ToolOutput::ok(text.into()));
            assert_eq!(
                edits.engine.take_round_progress(),
                expected,
                "{name}: {text}"
            );
            edits.engine.evidence_compacted();
        }
    }
}

#[test]
fn productive_rounds_preserve_real_work_in_mixed_batches_and_reject_reverts() {
    let mut edits = Edits::new();
    edits.commit("a.txt", "A");
    assert_eq!(
        edits.engine.take_round_progress(),
        RoundProgress::Productive
    );
    edits.commit("a.txt", "B");
    let failed = edits.call("read", serde_json::json!({"path": "missing"}));
    edits.settle(&failed, vec![], ToolOutput::err("missing file"));
    assert_eq!(
        edits.engine.take_round_progress(),
        RoundProgress::Productive
    );
    edits.commit("a.txt", "A");
    assert_ne!(
        edits.engine.take_round_progress(),
        RoundProgress::Productive
    );
    edits.commit("a.txt", "A");
    assert_ne!(
        edits.engine.take_round_progress(),
        RoundProgress::Productive
    );
}

#[test]
fn productive_rounds_require_new_actual_verification_not_reuse_or_claims() {
    let mut edits = Edits::new();
    for (ran, reused, status, expected) in [
        (false, false, "passed", RoundProgress::Neutral),
        (false, true, "passed", RoundProgress::Neutral),
        (true, false, "unverified", RoundProgress::Neutral),
        (true, false, "passed", RoundProgress::Productive),
        (true, false, "passed", RoundProgress::Neutral),
    ] {
        let call = edits.call("verify", serde_json::json!({}));
        let mut output = ToolOutput::ok("check receipt".into());
        output.data = Some(serde_json::json!({"results": [{
            "command": "cargo test", "status": status, "ran": ran, "reused": reused
        }]}));
        edits.settle(&call, vec![], output);
        assert_eq!(edits.engine.take_round_progress(), expected);
    }
    edits.commit("a.txt", "fixed");
    edits.engine.take_round_progress();
    let call = edits.call("verify", serde_json::json!({}));
    let mut output = ToolOutput::ok("check receipt".into());
    output.data = Some(serde_json::json!({"results": [{
        "command": "cargo test", "status": "passed", "ran": true, "reused": false
    }]}));
    edits.settle(&call, vec![], output);
    assert_eq!(
        edits.engine.take_round_progress(),
        RoundProgress::Productive
    );
}

#[test]
fn productive_rounds_include_novel_git_observations_not_mutating_receipts() {
    let mut edits = Edits::new();
    for action in ["status", "diff", "log", "show", "blame"] {
        for (text, expected) in [
            ("original evidence", RoundProgress::Productive),
            ("original evidence", RoundProgress::Stalled),
            ("new evidence", RoundProgress::Productive),
        ] {
            let call = edits.call("git", serde_json::json!({"action": action}));
            edits.settle(&call, vec![], ToolOutput::ok(text.into()));
            assert_eq!(edits.engine.take_round_progress(), expected, "{action}");
        }
    }
    for action in ["add", "commit", "push", "switch"] {
        let call = edits.call("git", serde_json::json!({"action": action}));
        edits.settle(&call, vec![], ToolOutput::ok("successful operation".into()));
        assert_eq!(edits.engine.take_round_progress(), RoundProgress::Neutral);
    }
}

#[test]
fn productive_rounds_native_captures_use_pixels_and_target_not_receipt_prose() {
    use crate::runtime::execution::NativeCapture;
    for name in ["browser", "computer"] {
        let mut edits = Edits::new();
        for (index, (pixels, target, expected)) in [
            (
                b"first".as_slice(),
                "url:https://example.test/",
                RoundProgress::Productive,
            ),
            (
                b"first".as_slice(),
                "url:https://example.test/",
                RoundProgress::Stalled,
            ),
            (
                b"changed".as_slice(),
                "url:https://example.test/",
                RoundProgress::Productive,
            ),
            (
                b"changed".as_slice(),
                "window:other",
                RoundProgress::Productive,
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let call = edits.call(name, serde_json::json!({"action": "screenshot"}));
            let output = ToolOutput::ok(format!("screenshot receipt {index}")).with_captures(vec![
                NativeCapture::new(pixels, "image/png", Some(target.into())),
            ]);
            edits.settle(&call, vec![], output);
            assert_eq!(
                edits.engine.take_round_progress(),
                expected,
                "{name}: {index}"
            );
            edits.engine.evidence_compacted();
        }
        let call = edits.call(name, serde_json::json!({"action": "screenshot"}));
        let output = ToolOutput::ok("unsettled capture".into())
            .with_captures(vec![NativeCapture::new(b"new", "image/png", None)])
            .with_effects(Effects::Unknown);
        let (_, stop) = edits.settle(&call, vec![], output);
        assert!(stop.is_some());
        assert_eq!(edits.engine.take_round_progress(), RoundProgress::Stalled);
    }
}

struct ObservationContract {
    name: &'static str,
    read_only: bool,
}

impl crate::tools::integrations::ext::Tool for ObservationContract {
    fn name(&self) -> &str {
        self.name
    }
    fn schema(&self) -> serde_json::Value {
        serde_json::json!({})
    }
    fn needs_approval(&self, _: &serde_json::Value) -> bool {
        true
    }
    fn read_only_hint(&self) -> bool {
        self.read_only
    }
    fn concurrency(
        &self,
        args: &serde_json::Value,
    ) -> crate::tools::integrations::ext::Concurrency {
        use crate::tools::integrations::ext::Concurrency;
        if args["action"] == "inspect" {
            Concurrency::Shared
        } else {
            Concurrency::Exclusive
        }
    }
    fn call(
        &self,
        _: &crate::tools::integrations::ext::ToolContext,
        _: &serde_json::Value,
    ) -> ToolOutput {
        panic!("progress accounting must never execute the tool")
    }
}

#[test]
fn productive_rounds_respect_operation_contracts_and_bookkeeping_neutrality() {
    for (name, read_only, action, effects, expected) in [
        (
            "external",
            false,
            "inspect",
            Effects::None,
            RoundProgress::Productive,
        ),
        (
            "external",
            true,
            "lookup",
            Effects::Known,
            RoundProgress::Productive,
        ),
        (
            "external",
            false,
            "mutate",
            Effects::None,
            RoundProgress::Neutral,
        ),
        (
            "external",
            true,
            "lookup",
            Effects::Unknown,
            RoundProgress::Stalled,
        ),
        (
            "todo",
            true,
            "inspect",
            Effects::None,
            RoundProgress::Neutral,
        ),
    ] {
        let mut edits = Edits::new();
        let contract = ObservationContract { name, read_only };
        let call = edits.call(name, serde_json::json!({"action": action}));
        let mut output = ToolOutput::ok("operation result".into()).with_effects(effects);
        edits.engine.settle(
            &edits.workspace,
            &call,
            &mut output,
            Settlement {
                tool: Some(&contract),
                ..Default::default()
            },
            |_| false,
        );
        assert_eq!(
            edits.engine.take_round_progress(),
            expected,
            "{name}: {action}: {effects:?}"
        );
    }
}

#[test]
fn shared_driver_bounds_stalled_rounds_across_compaction_and_continuations() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = Workspace::new(dir.path()).unwrap();
    for parent_drain in [false, true] {
        let mut engine = Engine::default();
        let mut rounds = 0;
        let error = engine
            .drive::<()>(|engine| {
                rounds += 1;
                // A changing diagnostic/call spelling is not successful recovery.
                let mut call = failing("read");
                call.arguments = serde_json::json!({"path": format!("missing-{rounds}")});
                engine.settle(
                    &workspace,
                    &call,
                    &mut ToolOutput::err(format!("missing file {rounds}")),
                    Default::default(),
                    |_| false,
                );
                // Multiple failing calls are still one assistant batch.
                engine.settle(
                    &workspace,
                    &call,
                    &mut ToolOutput::err("another failure in the same batch"),
                    Default::default(),
                    |_| false,
                );
                if parent_drain {
                    let progress = engine.take_round_progress();
                    engine.record_progress(progress);
                }
                engine.evidence_compacted();
                engine.transition(RecoveryTransition::AutomaticContinue);
                engine.transition(RecoveryTransition::DirectedContinue);
                Ok(Tick::Again)
            })
            .expect_err("stalled parent and worker adapters must stop");
        assert!(
            error.downcast_ref::<StalledRefusal>().is_some(),
            "{error:#}"
        );
        assert_eq!(
            rounds, 16,
            "a batch must be charged once, not per adapter drain"
        );
    }
}

#[test]
fn productive_evidence_rearms_stall_budget_but_bookkeeping_does_not() {
    let mut edits = Edits::new();
    let failed = edits.call("read", serde_json::json!({"path": "missing"}));
    for _ in 0..15 {
        edits.settle(&failed, vec![], ToolOutput::err("missing file"));
        edits.engine.finish_tool_round().unwrap();
    }
    let bookkeeping = edits.call("todo", serde_json::json!({"op":"done"}));
    edits.engine.settle(
        &edits.workspace,
        &bookkeeping,
        &mut ToolOutput::ok("task resolved".into()),
        Settlement {
            task_changed: true,
            ..Default::default()
        },
        |_| false,
    );
    edits.engine.finish_tool_round().unwrap();
    let new_evidence = edits.call("read", serde_json::json!({"path":"other"}));
    edits.settle(
        &new_evidence,
        vec![],
        ToolOutput::ok("a new finding".into()),
    );
    edits.engine.finish_tool_round().unwrap();
    let mut rounds = 0;
    let result = edits.engine.drive::<()>(|engine| {
        rounds += 1;
        engine.settle(
            &edits.workspace,
            &failed,
            &mut ToolOutput::err("missing file"),
            Default::default(),
            |_| false,
        );
        Ok(Tick::Again)
    });
    assert!(
        result
            .unwrap_err()
            .downcast_ref::<StalledRefusal>()
            .is_some()
    );
    assert_eq!(rounds, 16);
    edits.engine.transition(RecoveryTransition::Steering);
    assert!(
        edits
            .engine
            .drive(|_| Ok(Tick::Finished(())))
            .unwrap()
            .is_some()
    );
}

#[test]
fn shared_budget_stops_before_the_next_final_request_or_publication() {
    use super::super::turn::progress::{Rung, STOP_AT, Setback};
    for parent_settlement in [false, true] {
        let mut engine = Engine::default();
        let mut requests = 0;
        let mut published = false;
        let error = engine
            .drive(|engine| {
                requests += 1;
                if requests > STOP_AT {
                    published = true;
                    return Ok(Tick::Finished(completed_report()));
                }
                // Mixed mechanisms must share one allowance, even for alternating call-free
                // recovery and tool batches. Neutral bookkeeping and compaction repay no debt.
                if requests % 2 == 0 {
                    engine.round_progress = RoundProgress::Stalled;
                    if parent_settlement {
                        engine.finish_tool_round()?;
                    }
                } else {
                    let rung = engine.setback(Setback::UnusableReply);
                    assert_eq!(rung, Rung::Retry);
                }
                engine.evidence_compacted();
                Ok(Tick::Again)
            })
            .expect_err("the cap must stop before asking for a final answer");
        assert!(
            error.downcast_ref::<StalledRefusal>().is_some(),
            "{error:#}"
        );
        assert_eq!(requests, STOP_AT);
        assert!(!published);
    }
}

#[test]
fn terminal_batch_is_checked_by_the_adapter_before_publication() {
    use super::super::turn::progress::{STOP_AT, Setback};
    let mut engine = Engine::default();
    for _ in 1..STOP_AT {
        engine.setback(Setback::NoAnswer);
    }
    let mut published = false;
    let error = engine
        .drive(|engine| {
            engine.round_progress = RoundProgress::Stalled;
            engine.finish_tool_round()?;
            published = true;
            Ok(Tick::Finished(completed_report()))
        })
        .expect_err("a terminal batch cannot publish a completed candidate at the cap");
    assert!(
        error.downcast_ref::<StalledRefusal>().is_some(),
        "{error:#}"
    );
    assert!(!published);
}

#[test]
fn external_source_repair_releases_only_the_matching_failed_operation() {
    let mut edits = Edits::new();
    let read = edits.call("read", serde_json::json!({"path":"created.txt"}));
    edits.settle(&read, vec![], ToolOutput::err("missing file"));
    assert!(edits.engine.rejection_at(&edits.workspace, &read).is_some());
    edits.write("other.txt", "unrelated");
    assert!(edits.engine.rejection_at(&edits.workspace, &read).is_some());
    edits.write("created.txt", "repaired externally");
    assert!(edits.engine.rejection_at(&edits.workspace, &read).is_none());
    // A second failure against the new source is a new barrier, not a blanket retry grant.
    edits.settle(&read, vec![], ToolOutput::err("still fails"));
    assert!(edits.engine.rejection_at(&edits.workspace, &read).is_some());
}

#[test]
fn a_successful_state_changing_shell_command_releases_unknown_dependency_shell_barriers() {
    let mut edits = Edits::new();
    let build = edits.call("bash", serde_json::json!({"command":"make"}));
    edits.settle(
        &build,
        vec![],
        ToolOutput::err("stdio.h: No such file or directory"),
    );
    let read = edits.call("read", serde_json::json!({"path":"missing.txt"}));
    edits.settle(&read, vec![], ToolOutput::err("missing file"));
    // A plain inspection changes nothing, so the build stays withheld.
    let look = edits.call("bash", serde_json::json!({"command":"ls /usr/include"}));
    edits.settle(&look, vec![], ToolOutput::ok("stdio.h".into()));
    assert!(
        edits
            .engine
            .rejection_at(&edits.workspace, &build)
            .is_some()
    );
    // A failed install is not a repair.
    let failed = edits.call(
        "bash",
        serde_json::json!({"command":"apt-get install -y libc6-dev"}),
    );
    edits.settle(&failed, vec![], ToolOutput::err("E: Unmet dependencies"));
    assert!(
        edits
            .engine
            .rejection_at(&edits.workspace, &build)
            .is_some()
    );
    let install = edits.call(
        "bash",
        serde_json::json!({"command":"apt-get update && apt-get install -y libc6-dev"}),
    );
    edits.settle(
        &install,
        vec![],
        ToolOutput::ok("Setting up libc6-dev".into()),
    );
    assert!(
        edits
            .engine
            .rejection_at(&edits.workspace, &build)
            .is_none()
    );
    // A failure tied to a known file still waits for that file to change.
    assert!(edits.engine.rejection_at(&edits.workspace, &read).is_some());
}
#[test]
fn native_reset_repairs_only_the_matching_eval_namespace_and_never_unknown_effects() {
    use crate::runtime::execution::EvalNamespace;
    let mut edits = Edits::new();
    let js = edits.call(
        "eval",
        serde_json::json!({"language":"js","code":"const value = 1"}),
    );
    let py = edits.call("eval", serde_json::json!({"code":"read_state()"}));
    for call in [&js, &py] {
        edits.settle(call, vec![], ToolOutput::err("namespace conflict"));
    }
    let reset = edits.call(
        "eval",
        serde_json::json!({"action":"reset","language":"js"}),
    );
    let mut forged = ToolOutput::ok("reset complete".into());
    forged.data = Some(serde_json::json!({"reset":true}));
    edits.settle(&reset, vec![], forged);
    assert!(
        barred(&mut edits, &js),
        "payload JSON is not native reset evidence"
    );
    let mut actual = ToolOutput::ok("reset complete".into());
    actual.execution.namespace_reset = Some(EvalNamespace::JavaScript);
    edits.settle(&reset, vec![], actual);
    assert!(!barred(&mut edits, &js));
    assert!(barred(&mut edits, &py));
    edits.settle(
        &js,
        vec![],
        ToolOutput::err("transport interrupted").with_effects(Effects::Unknown),
    );
    let mut actual = ToolOutput::ok("reset complete".into());
    actual.execution.namespace_reset = Some(EvalNamespace::JavaScript);
    edits.settle(&reset, vec![], actual);
    assert!(
        edits.engine.pending_refusal().is_some(),
        "reset cannot authorize uncertain-effect continuation"
    );
}

#[test]
fn a_malformed_shell_command_hint_names_the_command_only_for_command_line_errors() {
    let bash = |command: &str| ToolCall {
        id: "b".into(),
        name: "bash".into(),
        arguments: serde_json::json!({ "command": command }),
        malformed_arguments: false,
    };
    let hint = malformed_command_hint(
        &bash("python3 -m venv.venv"),
        "/usr/bin/python3: No module named venv.venv",
    )
    .expect("a missing module points at the command line");
    assert!(hint.contains("`python3 -m venv.venv`"), "{hint}");
    assert!(hint.contains("spaces between arguments"), "{hint}");
    assert!(malformed_command_hint(&bash("cargo test"), "test result: FAILED").is_none());
    let read = ToolCall {
        name: "read".into(),
        arguments: serde_json::json!({ "command": "x", "path": "a" }),
        ..bash("x")
    };
    assert!(malformed_command_hint(&read, "No such file or directory").is_none());
}

#[test]
fn failed_python_check_keeps_the_compiler_diagnostic_without_recursive_notices() {
    let mut edits = Edits::new();
    let check = edits.call(
        "bash",
        serde_json::json!({"command":"python3 -m py_compile dungeon_game.py"}),
    );
    let diagnostic = "File \"dungeon_game.py\", line 25\n    print(\"\n          ^\nSyntaxError: unterminated string literal";
    edits.settle(&check, vec![], ToolOutput::err(diagnostic));
    let first = edits.engine.rejection_at(&edits.workspace, &check).unwrap();
    assert!(first.text.contains(diagnostic), "{first:?}");
    assert!(!first.text.contains("<dial-notice"), "{first:?}");
    edits.settle(&check, vec![], first.clone());
    let second = edits.engine.rejection_at(&edits.workspace, &check).unwrap();
    assert_eq!(
        second.text, first.text,
        "refusals must not replace executed diagnostics"
    );
}

#[test]
fn unchanged_failed_calls_prompt_a_different_diagnostic_without_waiving_verification() {
    for (name, first_args, other_args) in [
        (
            "bash",
            serde_json::json!({"command": "cargo test --lib"}),
            serde_json::json!({"command": "cargo test --doc"}),
        ),
        (
            "read",
            serde_json::json!({"path": "a.rs"}),
            serde_json::json!({"path": "b.rs"}),
        ),
    ] {
        let mut edits = Edits::new();
        let call = edits.call(name, first_args.clone());
        let other = edits.call(name, other_args);
        for failed in [&call, &other] {
            assert!(!barred(&mut edits, failed));
            let (text, _) = edits.settle(failed, vec![], ToolOutput::err("original diagnostic"));
            assert!(!text.contains("materially different diagnostic"), "{text}");
        }

        let retry = edits.call(name, first_args);
        let refusal = edits.engine.rejection_at(&edits.workspace, &retry).unwrap();
        assert!(refusal.text.contains("original diagnostic"));
        let (text, stop) = edits.settle(&retry, vec![], refusal);
        assert!(stop.is_none());
        assert!(
            text.contains("Summarize what the prior results rule out"),
            "{text}"
        );
        assert!(text.contains("materially different diagnostic"), "{text}");
        assert!(text.contains("rerun the required check"), "{text}");
        assert!(text.contains("report what remains unverified"), "{text}");
    }
}

#[test]
fn declared_shell_inputs_ignore_unrelated_mutations_inside_and_outside_git() {
    for git in [false, true] {
        let mut edits = Edits::new();
        if git {
            assert!(
                std::process::Command::new("git")
                    .args(["init", "-q"])
                    .current_dir(edits.workspace.root())
                    .status()
                    .unwrap()
                    .success()
            );
            assert!(
                std::process::Command::new("git")
                    .args([
                        "-c",
                        "user.name=Test",
                        "-c",
                        "user.email=test@example.invalid",
                        "commit",
                        "-q",
                        "--allow-empty",
                        "-m",
                        "baseline"
                    ])
                    .current_dir(edits.workspace.root())
                    .status()
                    .unwrap()
                    .success()
            );
        }
        edits.write("dungeon_game.py", "print(\"\n");
        let check = edits.call(
            "bash",
            serde_json::json!({
                "command":"python3 -m py_compile dungeon_game.py", "check":true,
                "check_paths":["dungeon_game.py"]
            }),
        );
        edits.settle(
            &check,
            vec![],
            ToolOutput::err("SyntaxError: unterminated string literal"),
        );
        assert!(barred(&mut edits, &check));
        edits.write("other.txt", "unrelated change");
        let write = edits.call(
            "write",
            serde_json::json!({"path":"other.txt","content":"unrelated change"}),
        );
        edits.settle(
            &write,
            vec![edits.path("other.txt")],
            ToolOutput::ok("written".into()),
        );
        assert!(
            barred(&mut edits, &check),
            "unrelated edits cannot release a known-input check (git={git})"
        );
        edits.write("dungeon_game.py", "print()\n");
        assert!(
            !barred(&mut edits, &check),
            "external repair releases the matching check (git={git})"
        );
    }
}

fn process_error(message: &str, code: i32) -> ToolOutput {
    ToolOutput::err(message).with_process(crate::runtime::execution::ProcessOutcome {
        started: true,
        exit_code: Some(code),
        signal: None,
        timed_out: false,
        cancelled: false,
        output_complete: true,
    })
}

#[test]
fn negative_probes_keep_nonzero_status_without_failure_coaching() {
    use crate::agent::behavior::failure_guidance::{ResultKind, result_kind};
    use crate::runtime::execution::{Completeness, OutputIntegrity};
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::new(dir.path()).unwrap();
    for (command, check, bytes, kind) in [
        (
            "grep -q 'two words' file",
            false,
            0,
            ResultKind::NegativeDiscovery,
        ),
        ("rg needle file", false, 0, ResultKind::NegativeDiscovery),
        ("command -v absent", false, 0, ResultKind::NegativeDiscovery),
        ("test -d missing", false, 0, ResultKind::NegativeDiscovery),
        ("test -d missing", true, 0, ResultKind::FailedVerification),
        ("grep word file", false, 20, ResultKind::ExecutionError),
        (
            "grep word file 2>/dev/null",
            false,
            0,
            ResultKind::ExecutionError,
        ),
        (
            "broken | grep word file",
            false,
            0,
            ResultKind::ExecutionError,
        ),
        (
            "test -f missing; exit 1",
            false,
            0,
            ResultKind::ExecutionError,
        ),
    ] {
        let mut call = failing("bash");
        call.arguments = serde_json::json!({"command":command,"check":check});
        let mut output =
            process_error("[exit code: 1]", 1).with_output_integrity(OutputIntegrity {
                capture: Completeness::Complete,
                original_bytes: Some(bytes),
                ..Default::default()
            });
        let mut engine = Engine::default();
        engine.settle(&ws, &call, &mut output, Default::default(), |_| false);
        assert_eq!(result_kind(&call, &output, false), kind, "{command}");
        assert!(output.is_error && output.text.contains("[exit code: 1]"));
        let negative = kind == ResultKind::NegativeDiscovery;
        assert_eq!(output.text.contains("Probe returned false"), negative);
        assert_eq!(output.text.contains(RETRY_BARRIER_NOTICE), !negative);
        assert_eq!(output.text.contains("<dial-notice"), !negative);
        assert_eq!(
            result_kind(&call, &output, true),
            ResultKind::FailedVerification
        );
        output.execution.effects = Effects::Unknown;
        assert_eq!(result_kind(&call, &output, false), ResultKind::Uncertain);
    }
}

#[test]
fn failure_evidence_install_pivots_once_across_targets_and_masked_exits() {
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::new(dir.path()).unwrap();
    let mut engine = Engine::default();
    for (command, code, pivot) in [
        ("pip install --target a pkg", 1, false),
        ("pip install --target b other", 1, false),
        ("python3 -m pip install -t c other 2>&1 | tail", 0, true),
        ("pip3 install other --target=d", 1, false),
        ("pip install other", 0, false),
        ("pip install other -t e | tail", 0, false),
        ("pip install --target=f other | tail", 0, true),
    ] {
        let mut call = failing("bash");
        call.arguments = serde_json::json!({"command":command});
        assert!(engine.rejection_at(&ws, &call).is_none(), "{command}");
        let mut out = process_error("diagnostic", code);
        out.is_error = code != 0;
        engine.settle(&ws, &call, &mut out, Default::default(), |_| false);
        assert_eq!(out.is_error, code != 0);
        assert!(out.text.starts_with("diagnostic"));
        assert_eq!(
            out.text.contains("standard library"),
            pivot,
            "{command}: {}",
            out.text
        );
    }
}

#[test]
fn failure_evidence_distinguishes_presentation_from_a_repair() {
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::new(dir.path()).unwrap();
    let mut engine = Engine::default();
    let mut call = failing("bash");
    call.arguments = serde_json::json!({"command":"missing-tool input"});
    let mut out = process_error("bash: missing-tool: command not found", 127);
    engine.settle(&ws, &call, &mut out, Default::default(), |_| false);
    let mut withheld = 0;
    for focus in [
        serde_json::json!({"head":2}),
        serde_json::json!({"tail":10}),
    ] {
        call.arguments["output"] = focus;
        withheld += usize::from(engine.rejection_at(&ws, &call).is_some());
    }
    assert_eq!(withheld, 2);
    call.arguments["cwd"] = "other".into();
    assert!(engine.rejection_at(&ws, &call).is_none());
}

#[cfg(unix)]
#[test]
fn failure_evidence_survives_listing_but_not_repair() {
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::new(dir.path()).unwrap();
    let mut engine = Engine::default();
    let mut run = |cmd: &str, mut out: ToolOutput| {
        let mut call = failing("bash");
        call.arguments = serde_json::json!({"command":cmd});
        assert!(engine.rejection_at(&ws, &call).is_none());
        engine.settle(&ws, &call, &mut out, Default::default(), |_| false);
        out.text
    };
    let error = || process_error("cp: source -> /tmp/a: No such file or directory", 1);
    assert!(!run("cp source /tmp/a && inspect /tmp/a", error()).contains("Same obstacle"));
    run("ls -la", ToolOutput::ok("source".into()));
    assert!(
        !run("other", process_error("other: command not found", 127)).contains("Same obstacle")
    );
    let repeated = run(
        "cp source /tmp/b && inspect /tmp/b",
        process_error("cp: source -> /tmp/b: No such file or directory", 1),
    );
    assert!(repeated.starts_with("cp: source -> /tmp/b:"));
    assert!(!repeated.contains("times in a row"), "{repeated}");
    assert!(
        repeated.contains("Same obstacle") && repeated.contains("TMPDIR"),
        "{repeated}"
    );
    for (cmd, diagnostic) in [
        (
            "cp another /tmp/c",
            "cp: another -> /tmp/c: No such file or directory",
        ),
        (
            "cp source /tmp/sub/c",
            "cp: source -> /tmp/sub/c: No such file or directory",
        ),
        (
            "cp source /tmp/d",
            "cp: source -> /tmp/d: Permission denied",
        ),
    ] {
        let text = run(cmd, process_error(diagnostic, 1));
        assert!(!text.contains("Same obstacle"), "{text}");
    }
    run("mkdir work", ToolOutput::ok(String::new()));
    assert!(
        !run(
            "cp source /tmp/c",
            process_error("cp: source -> /tmp/c: No such file or directory", 1)
        )
        .contains("Same obstacle")
    );
}

#[test]
fn failure_evidence_expires_on_sidecar_change() {
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::new(dir.path()).unwrap();
    let mut engine = Engine::default();
    let mut call = failing("read");
    call.arguments = serde_json::json!({"path":"store.db"});
    std::fs::write(dir.path().join("store.db"), b"SQLite format 3\0").unwrap();
    let mut out = ToolOutput::err("table not found");
    engine.settle(&ws, &call, &mut out, Default::default(), |_| false);
    assert!(engine.rejection_at(&ws, &call).is_some());
    std::fs::write(dir.path().join("store.db-wal"), b"new frames").unwrap();
    assert!(engine.rejection_at(&ws, &call).is_none());
}

#[test]
fn failure_evidence_is_scoped_to_completed_process_and_literal_chain() {
    let mut edits = Edits::new();
    let call = edits.call(
        "bash",
        serde_json::json!({"command":"cp in out && inspect out"}),
    );
    edits.settle(
        &call,
        vec![],
        process_error("inspect: command not found", 127),
    );
    let mut variant = call.clone();
    variant.arguments["command"] = "cp 'in' out&& inspect  \"out\"".into();
    assert!(barred(&mut edits, &variant));
    for cmd in [
        "cp in other && inspect other",
        "cp in out || inspect out",
        "cp in out && inspect $out",
    ] {
        variant.arguments["command"] = cmd.into();
        assert!(!barred(&mut edits, &variant));
    }
    let mut bad = edits.call(
        "bash",
        serde_json::json!({"command":"check", "output":{"pattern":"["}}),
    );
    edits.settle(&bad, vec![], ToolOutput::err("invalid pattern"));
    bad.arguments["output"] = serde_json::json!({"tail":3});
    assert!(!barred(&mut edits, &bad));
}

#[test]
fn failure_evidence_missing_program_is_advisory_and_scoped() {
    let mut edits = Edits::new();
    let mut call = edits.call("bash", serde_json::json!({"command":"noexe input"}));
    let error = || process_error("noexe: command not found", 127);
    edits.settle(&call, vec![], error());
    for (cmd, same) in [("noexe other", true), ("different", false)] {
        call.arguments["command"] = cmd.into();
        assert!(!barred(&mut edits, &call));
        let out = if same {
            error()
        } else {
            process_error("different: command not found", 127)
        };
        let (text, _) = edits.settle(&call, vec![], out);
        assert_eq!(text.contains("Same obstacle"), same, "{text}");
    }
    call.arguments = serde_json::json!({"command":"noexe input", "session":"other"});
    assert!(
        !edits
            .settle(&call, vec![], error())
            .0
            .contains("Same obstacle")
    );
}

#[test]
fn failure_evidence_script_variants_get_one_pivot_without_blocking_corrections() {
    let mut edits = Edits::new();
    let setup = (0..48)
        .map(|i| format!("field_{i} = decode(data, {i})\n"))
        .collect::<String>();
    for (source, index, code, pivot) in [
        ("records", 0, 1, false),
        ("other", 1, 1, false),
        ("records", 2, 2, false),
        ("records", 3, 1, true),
        ("records", 4, 1, false),
    ] {
        let command = format!(
            "python3 - <<'PY'\nfrom {source} import data, decode\n{setup}print(field_{index})\nPY"
        );
        let call = edits.call("bash", serde_json::json!({"command": command}));
        assert!(!barred(&mut edits, &call));
        let (text, _) = edits.settle(&call, vec![], process_error("decode failed", code));
        assert!(text.starts_with("decode failed"));
        assert_eq!(text.contains("Similar scripts failed"), pivot, "{text}");
        if pivot {
            assert!(!text.contains(crate::agent::prompts::recovery::REPEATED_DIAGNOSTIC));
        }
    }
}

#[test]
fn failure_evidence_wal_preflight_expires_after_repair_without_git() {
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::new(dir.path()).unwrap();
    let mut engine = Engine::default();
    let mut call = failing("bash");
    call.arguments = serde_json::json!({"command":"sqlite3 store.db .schema"});
    let wal = ws.root().join("store.db-wal");
    std::fs::write(&wal, b"invalid frames").unwrap();
    let mut out = ToolOutput::err("preflight").with_effects(Effects::None);
    out.execution.preflight_input = Some(wal.clone());
    engine.settle(&ws, &call, &mut out, Default::default(), |_| false);
    let mut denied = engine.rejection_at(&ws, &call).unwrap();
    engine.settle(&ws, &call, &mut denied, Default::default(), |_| false);
    std::fs::write(&wal, b"changed frames").unwrap();
    assert!(engine.rejection_at(&ws, &call).is_none());
}
