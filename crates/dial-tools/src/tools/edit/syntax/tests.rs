use super::*;
use SyntaxGate::{AdvisoryOnly, Block, LocalRepair};
thread_local! { pub(super) static PARSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }
#[test]
fn invalid_source_has_advisory_diagnostics_not_a_write_veto() {
    assert!(advisory(Path::new("a.rs"), "fn a() {}", "fn a( {").is_some());
    assert!(advisory(Path::new("a.rs"), "fn a( {", "fn a() {}").is_none());
    assert_eq!(
        report(Path::new("notes.txt"), "fn a( {")["supported"],
        false
    );
}

#[test]
fn a_syntax_refusal_says_nothing_landed_and_names_its_new_names() {
    let before = "WIDTH = 10\n\ndef draw(self):\n    pass\n";
    let after = "WIDTH = 10\nSIDEBAR_WIDTH = 5\n\ndef draw(self    :\n    pass\n";
    let refused = refusal(Path::new("a.py"), "a.py", before, after).expect("refused");
    assert!(
        refused.contains("Nothing from this edit exists in the file")
            && refused.contains("`SIDEBAR_WIDTH`")
            && !refused.contains("`draw`")
            && refused.contains("Fix the edit text and retry"),
        "{refused}"
    );
}

#[test]
fn a_large_syntax_refusal_suggests_smaller_edits_or_write() {
    let lines = |range: std::ops::Range<usize>| -> String {
        range
            .map(|n| format!("def f{n}():\n    return {n}\n"))
            .collect()
    };
    let before = lines(0..100);
    // Rewrite 50 of 100 functions with a syntax error: split into smaller edits.
    let block = lines(20..70);
    let broken = block.replace("def f30():", "def f30(:");
    let after = before.replace(&block, &broken.replace("return", "yield"));
    let refused = refusal(Path::new("a.py"), "a.py", &before, &after).expect("refused");
    assert!(refused.contains("split it into smaller edits"), "{refused}");
    assert!(!refused.contains("`write`"), "{refused}");
    // Rewriting the whole file: send it once with write.
    let whole = before
        .replace("return", "yield")
        .replace("def f0():", "def f0(:");
    let refused = refusal(Path::new("a.py"), "a.py", &before, &whole).expect("refused");
    assert!(refused.contains("`write`"), "{refused}");
}

#[test]
fn python_short_strings_reject_literal_newlines_but_not_valid_multiline_forms() {
    let path = Path::new("game.py");
    for source in [
        "print(\"\n\")\n",
        "print('before\nafter')\n",
        "print(r\"before\nafter\")\n",
        "print(f\"before\nafter\")\n",
        "print(\"before\\\\\nafter\")\n",
    ] {
        assert_eq!(report(path, source)["valid"], false, "{source:?}");
        assert!(
            refusal(path, "game.py", "print()\n", source).is_some(),
            "{source:?}"
        );
    }
    for source in [
        "print(\"\\n\")\n",
        "print(\"before\\\nafter\")\n",
        "print(\"before\\\r\nafter\")\n",
        "print(r\"before\\\nafter\")\n",
        "print('''before\nafter''')\n",
        "print(f\"\"\"before\n{1} after\"\"\")\n",
        "print(f\"{(\n1 + 2\n)}\")\n",
        "# not a string: \"\nprint('洞窟')\n",
    ] {
        assert_eq!(report(path, source)["valid"], true, "{source:?}");
        assert!(
            refusal(path, "game.py", "print()\n", source).is_none(),
            "{source:?}"
        );
    }
}

#[test]
fn local_repair_respects_witness_and_leaves_advisory_proposals_intact_on_abstention() {
    let (_dir, mut ws) = crate::tools::testkit::workspace();
    ws.edit_settings.auto_repair.enabled = true;
    ws.edit_settings.auto_repair.coach = true;
    let ws = ws.with_syntax_guard(true);
    let path = ws.root().join("values.py");
    let no_coach = |_: &crate::tools::EditRepairRequest| -> Result<String, String> {
        panic!("unexpected coach")
    };
    for (before, proposed, flags) in [
        ("v = f(1)", "v = f(2", &[false][..]),
        ("v = f(old)", "v = f(new.value", &[true]),
        ("v = f(1", "v = f(2", &[true]),
        ("v = f(1)", "v = f(\n    2\n)", &[true, true, true]),
        ("# )\nv = f(1)", "# ]\nv = f(2", &[true, true]),
    ] {
        let source = prepare_edit(
            &ws,
            &path,
            before,
            proposed,
            Some(flags),
            &mut Coach::new(Some(&no_coach)),
            LocalRepair,
        )
        .unwrap();
        assert_eq!(source.text, proposed);
    }
}

#[test]
fn edit_notes_header_change_but_does_not_reparse_body_edits() {
    let (_dir, ws) = crate::tools::testkit::workspace();
    let ws = ws.with_syntax_guard(true);
    let path = ws.root().join("sample.rs");
    let before = "fn check(n: u32) -> u32 { n + 1 }\n";
    for (after, parses, changed) in [
        ("fn check(n: u32) -> u32 { n + 2 }\n", 1, false),
        ("fn check(n: u64) -> u32 { n as u32 + 1 }\n", 2, true),
    ] {
        PARSES.set(0);
        let prepared = prepare_edit(
            &ws,
            &path,
            before,
            after,
            None,
            &mut Coach::new(None),
            Block,
        )
        .unwrap();
        assert_eq!(PARSES.get(), parses);
        assert_eq!(
            prepared
                .warnings
                .iter()
                .any(|line| line.contains("Declaration header changed: check")),
            changed
        );
    }
}

#[test]
fn only_guarded_regressions_pay_for_a_repair_candidate() {
    let (_dir, ws) = crate::tools::testkit::workspace();
    let path = ws.root().join("values.py");
    for enabled in [false, true] {
        for (guard, gate, src, count, expected, warns) in [
            (false, AdvisoryOnly, "v = f(2", 0, Some("v = f(2"), false),
            (true, AdvisoryOnly, "v = f(2", 2, Some("v = f(2"), true),
            (true, LocalRepair, "v = f(2)", 1, Some("v = f(2)"), false),
            (
                true,
                LocalRepair,
                "v = f(2",
                if enabled { 3 } else { 2 },
                Some(if enabled { "v = f(2)" } else { "v = f(2" }),
                true,
            ),
            (true, Block, "v = f(2)", 1, Some("v = f(2)"), false),
            (
                true,
                Block,
                "v = f(2",
                if enabled { 3 } else { 2 },
                enabled.then_some("v = f(2)"),
                enabled,
            ),
        ] {
            let mut ws = ws.clone().with_syntax_guard(guard);
            ws.edit_settings.auto_repair.enabled = enabled;
            PARSES.set(0);
            let result = prepare_edit(
                &ws,
                &path,
                "v = f(1)",
                src,
                Some(&[true]),
                &mut Coach::new(None),
                gate,
            );
            assert_eq!(PARSES.get(), count, "{enabled}/{guard}/{src}");
            assert_eq!(result.as_ref().ok().map(|v| v.text.as_str()), expected);
            if let Ok(value) = result {
                assert_eq!(!value.warnings.is_empty(), warns);
            }
        }
    }
    let mut ws = ws;
    ws.edit_settings.auto_repair.enabled = true;
    assert!(
        prepare_edit(
            &ws,
            &path,
            "v = f(1)",
            "v = f(2",
            Some(&[false]),
            &mut Coach::new(None),
            Block
        )
        .is_err()
    );
}

#[test]
fn coach_may_insert_syntax_but_not_change_authored_tokens_or_retry_per_file() {
    let (_dir, mut ws) = crate::tools::testkit::workspace();
    ws.edit_settings.auto_repair.enabled = true;
    ws.edit_settings.auto_repair.coach = true;
    let proposed = "result = check(limit + 1, 'x'";
    let before = "result = old()";
    let path = ws.root().join("values.py");
    for (answer, accepted) in [
        ("result = check(limit + 1, 'x')", true),
        ("result = check(limit + 1, 'x',)", false),
        ("result = check(limit + 1, 'x)')", false),
        ("result = check(li,mit + 1, 'x')", false),
        ("result = check(limit - 1, 'x')", false),
        ("result = check(limit + 2, 'x')", false),
        ("result = bypass(limit + 1, 'x')", false),
        ("result = check(limit + 1, 'x') # ok", false),
    ] {
        assert_eq!(report(&path, answer)["valid"], true);
        let calls = std::cell::Cell::new(0);
        let callback = |_: &crate::tools::EditRepairRequest| {
            calls.set(calls.get() + 1);
            Ok(answer.to_owned())
        };
        let mut coach = Coach::new(Some(&callback));
        let mut attempt = |path: &Path| {
            prepare_edit(
                &ws,
                path,
                before,
                proposed,
                Some(&[true]),
                &mut coach,
                Block,
            )
        };
        let result = attempt(&path);
        assert_eq!(result.is_ok(), accepted, "{answer}");
        if let Ok(source) = result {
            assert_eq!(source.text, answer);
            assert!(
                source
                    .warnings
                    .iter()
                    .any(|w| w.contains("Auto-repair (coach)"))
            );
        }
        assert!(attempt(&ws.root().join("other.py")).is_err());
        assert_eq!(calls.get(), 1);
    }
}

#[test]
fn neither_local_nor_coach_can_guess_which_side_of_arithmetic_to_close() {
    let (_dir, mut ws) = crate::tools::testkit::workspace();
    ws.edit_settings.auto_repair.enabled = true;
    ws.edit_settings.auto_repair.coach = true;
    let path = ws.root().join("values.py");
    for before in ["v = abs(a-b)", "v = abs(x+b)", "v = abs(x)+b"] {
        for answer in ["v = abs(a+b)", "v = abs(a)+b"] {
            let callback = |_: &crate::tools::EditRepairRequest| Ok(answer.to_owned());
            let result = prepare_edit(
                &ws,
                &path,
                before,
                "v = abs(a+b",
                Some(&[true]),
                &mut Coach::new(Some(&callback)),
                Block,
            );
            assert!(result.is_err(), "{before} -> {answer}");
        }
    }
}

#[test]
fn local_repair_rejects_movable_closers() {
    let (_dir, ws) = crate::tools::testkit::workspace();
    let path = ws.root().join("values.py");
    for (before, broken) in [
        ("v = f(old).value", "v = f(new.value"),
        ("v = f(old.value)", "v = f(new.value"),
        ("v = f(old)[0]", "v = f(new[0]"),
        ("v = f(old[0])", "v = f(new[0]"),
        ("v = f(old)()", "v = f(new()"),
        ("v = f(old), other", "v = f(new, other"),
        ("v = f(old, other)", "v = f(new, other"),
        ("v = [old, other]", "v = [new, other"),
        ("v = [old], other", "v = [new, other"),
    ] {
        assert!(
            prepare_edit(
                &ws,
                &path,
                before,
                broken,
                Some(&[true]),
                &mut Coach::new(None),
                Block
            )
            .is_err(),
            "{before} -> {broken}"
        );
    }
}

#[test]
fn local_repair_never_splits_a_merged_number() {
    let path = Path::new("values.py");
    let before = "v = f(1,2)";
    let prior = Parsed::parse(path, before).unwrap();
    // The grammar accepts leading zeros, so exercise the candidate rule directly.
    assert!(delimiter::restore(path, before, "v = f(032)", &prior).is_none());
}

#[test]
fn default_repair_preserves_the_changed_operand_across_guarded_grammars() {
    let (_dir, ws) = crate::tools::testkit::workspace();
    for (file, prefix, suffix) in [
        ("sample.py", "v = f(", "\r\n"),
        ("sample.js", "const v = f(", ";"),
        ("sample.ts", "const v = f(", ";"),
        ("sample.tsx", "const v = f(", ";"),
        ("sample.rs", "fn main() { f(", "; }"),
        ("sample.go", "package main\nfunc main() { f(", "; }"),
    ] {
        let path = ws.root().join(file);
        let before = format!("{prefix}old){suffix}");
        for operand in ["x", "longer_name", "café"] {
            for typo in ["", "]", "}"] {
                let broken = format!("{prefix}{operand}{typo}{suffix}");
                let prepared = prepare_edit(
                    &ws,
                    &path,
                    &before,
                    &broken,
                    Some(&[true, true]),
                    &mut Coach::new(None),
                    Block,
                )
                .unwrap_or_else(|e| panic!("{file}: {broken:?}: {e}"));
                assert_eq!(
                    prepared.text,
                    format!("{prefix}{operand}){suffix}"),
                    "{file}"
                );
            }
        }
    }
}
