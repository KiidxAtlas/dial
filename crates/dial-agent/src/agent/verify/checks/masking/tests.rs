use super::{Mask, masking};

const COMPARE: &str = r#"[ "$exp" = "$act" ] && echo MATCH || { echo MISMATCH; diff <(echo "$exp") <(echo "$act"); exit 1; }"#;

#[test]
fn mismatch_diagnostics_do_not_mask_an_unconditional_failure() {
    for command in [
        COMPARE,
        r#"test "$exp" = "$act" && echo MATCH || { echo MISMATCH; diff expected actual; exit 1; }"#,
        "test -e file || { diff -u expected actual; exit 2; }; echo done",
        "set -e; (configure && make) >log 2>&1 || { tail -50 log; exit 1; }; test -x bin",
        "{ configure && make; } >log 2>&1 || { head -n 5 log; exit 2; }; test -x bin",
    ] {
        assert_eq!(masking(command), None, "{command}");
    }
    for body in [
        "diff expected actual; exit 0",
        "diff expected actual; exit 256",
        "diff expected actual; exit $status",
        "diff expected actual; exit 1 2",
        "exit 0; diff expected actual; exit 1",
        "tail -50 log; exit 0",
        "tail -50 log & exit 1",
        "echo failed; exit 0; exit 1",
        "diff expected actual | tail; exit 1",
        "diff <(run | tail) actual; exit 1",
        "diff expected actual; echo failed",
    ] {
        let command = format!("test -e file || {{ {body}; }}");
        assert!(masking(&command).is_some(), "{command}");
    }
    assert_eq!(masking("test -e file || exit 256"), Some(Mask::Or));
}

#[test]
fn failure_diagnostic_does_not_cover_a_separate_pipeline() {
    let command = "set -e; make >log || { tail log; exit 1; }; report | tail";
    assert_eq!(masking(command), Some(Mask::Pipeline));
    for group in ["{ test -s x; echo ok; }", "(test -s x; echo ok)"] {
        let command = format!("set -e; {group} >log || {{ tail log; exit 1; }}");
        assert!(masking(&command).is_some(), "{command}");
    }
}

#[test]
fn guarded_comparisons_still_check_upstream_pipelines() {
    let setup = "exp=$(for f in a b; do cat $f | awk '{print $1}' | wc -l; done | sort); act=$(tail -n +2 ../summary.csv | sort)";
    assert_eq!(masking(&format!("{setup}; {COMPARE}")), None);
    assert_eq!(masking(&format!("log=$(run | tail); {COMPARE}")), None);
    let piped = format!("set -o pipefail; act=$(run | sort); {COMPARE}");
    assert_eq!(masking(&piped), Some(Mask::Unchecked));
    assert_eq!(masking(&format!("set -e; {piped}")), None);
    for prefix in ["act=$(run | sort);", "run | tail &&"] {
        let command = format!("{prefix} {COMPARE}");
        assert_eq!(masking(&command), Some(Mask::Pipeline), "{command}");
    }
}

#[test]
fn env_is_judged_by_the_program_it_launches() {
    for launch in [
        "env python3 -c 'assert False'",
        "/usr/bin/env python3 -c 'assert False'",
        "env -i PATH=/bin A=\"x y\" python3 -c 'assert False'",
        "env -u HOME -- ./run_tests",
        "env -C sub --unset=HOME ./run_tests",
        "env -S 'python3 test_x.py'",
        "env env ./run_tests",
        "env $RUNNER",
    ] {
        assert_eq!(
            masking(&format!("{launch} || true")),
            Some(Mask::Or),
            "{launch}"
        );
        assert_eq!(
            masking(&format!("{launch} | tail -5")),
            Some(Mask::Pipeline),
            "{launch}"
        );
        assert_eq!(masking(launch), None, "{launch}");
    }
    // Printing the environment, or launching a display, hides nothing.
    for shown in ["env", "env A=1", "env A=1 cat log", "env -i"] {
        assert_eq!(masking(&format!("{shown} | grep -q x")), None, "{shown}");
    }
    // `env set -e` runs a program; it does not change this shell.
    assert_eq!(
        masking("env set -e; python3 test_x.py; echo done"),
        Some(Mask::TrailingDisplay)
    );
}

#[test]
fn a_saved_status_survives_cleanup_only_when_the_exit_reports_it() {
    for command in [
        "python3 test_x.py; rc=$?; rm test_x.py; exit $rc",
        "f=/tmp/check.py; cat > \"$f\" <<'EOF'\nassert True\nEOF\npython3 \"$f\"; rc=$?; rm \"$f\"; exit $rc",
        "pytest; status=\"$?\"; echo \"rc $status\"; rm -rf tmp; exit \"${status}\"",
    ] {
        assert_eq!(masking(command), None, "{command}");
    }
    for command in [
        "pytest; rc=$?; rm x",
        "pytest; rc=$?; rm x; exit 0",
        "pytest; rc=$?; rm x; exit $other",
        "pytest; rc=0; rm x; exit $rc",
        "pytest; rc=$?; rc=0; exit $rc",
        "pytest; echo done; rc=$?; exit $rc",
        "pytest; rc=$?; exit 0; exit $rc",
        "pytest; rc=$?; read rc < f; exit $rc",
        "pytest a; rc=$?; pytest b; exit $rc",
        "pytest | tail; rc=$?; rm x; exit $rc",
        "pytest || true; rc=$?; rm x; exit $rc",
        "rm() { rc=0; }; pytest; rc=$?; rm x; exit $rc",
        "pytest; rc=$?; echo $((rc=0)); exit $rc",
    ] {
        assert!(masking(command).is_some(), "{command}");
    }
}

#[test]
fn only_a_plain_search_or_test_can_be_negated() {
    for command in [
        "test -z \"$(git status --porcelain)\" && ! git grep -nE '^(<<<<<<<|>>>>>>>)' -- _includes && git log --oneline -n 4",
        "! grep -q TODO src/a.py",
        "! grep -q TODO src/a.py || exit 1; echo done",
        "! test -e build.tmp && pytest -q",
        "! [ -e build.tmp ]",
    ] {
        assert_eq!(masking(command), None, "{command}");
    }
    for command in [
        "! ./run_tests",
        "! pytest -q && echo ok",
        "! git diff --exit-code",
        "! ldd app | grep -q X11",
        "! cat log | grep -q ERROR",
        "! grep ERROR log | python3 check.py",
        "! grep -q ERROR log 2>/dev/null",
        "! grep -q ERROR log &>/dev/null",
        "! grep -qs ERROR log",
        "! grep -q \"$(make_pattern)\" log",
        "! [ \"$(./run)\" = bad ]",
        "! (grep -q ERROR log)",
    ] {
        assert_eq!(masking(command), Some(Mask::Negated), "{command}");
    }
    // `set -e` ignores a failing `!` command, so a later statement hides it.
    for command in [
        "set -e; ! grep -q TODO a.py; echo done",
        "set -e\n! grep -q TODO a.py\npytest -q",
        "! grep -q TODO a.py || true",
    ] {
        assert!(masking(command).is_some(), "{command}");
    }
}

/// Checks saved from benchmark runs, shortened. Each exits nonzero when its check fails.
#[test]
fn sound_benchmark_checks_are_not_refused() {
    for command in [
        // Conditions inside a capture select files; the final `diff` decides the exit.
        "cd logs && t=$(mktemp) && { for s in a b; do files=$(for f in *.log; do d=${f%%_*}; if [[ ! $d < $s && ! $d > z ]]; then echo $f; fi; done); echo \"$s,$(cat $files | grep -c x)\"; done; } > \"$t\" && diff \"$t\" ../summary.csv && echo MATCH; rc=$?; rm -f \"$t\"; exit $rc",
        // Saving a script that contains assertions is not running it.
        "mkdir -p \"${TMPDIR:-/tmp}\" && cat > \"${TMPDIR:-/tmp}/check_run.py\" <<'EOF'\nassert 1 == 1\nEOF\npython3 \"${TMPDIR:-/tmp}/check_run.py\"",
        "f=\"${TMPDIR:-/tmp}/check_run.py\"; cat > \"$f\" <<'EOF'\nassert 1 == 1\nEOF\npython3 \"$f\"; rc=$?; rm \"$f\"; exit $rc",
        // A recount whose loop selects files with `[[ … ]]`, compared by the final `diff`.
        r##"cd /app && t=$(mktemp) && echo "period,severity,count" > "$t" && for spec in today:2025-08-12 last_7_days:2025-08-06 last_30_days:2025-07-14 month_to_date:2025-08-01 total:0000-00-00; do
  p=${spec%:*}; s=${spec#*:}
  for sev in ERROR WARNING INFO; do
    n=$(for f in logs/*.log; do d=${f#logs/}; d=${d%%_*}; if [[ $p == total || ( ! $d < $s && ! $d > 2025-08-12 ) ]]; then echo "$f"; fi; done | xargs cat | grep -cE "^[0-9-]+ [0-9:]+ \[$sev\] ")
    echo "$p,$sev,$n" >> "$t"
  done
done
diff "$t" summary.csv && echo MATCH; rc=$?; rm -f "$t"; exit $rc"##,
        // The same, printing a message that depends on the saved status.
        r##"set -o pipefail; t=$(mktemp) || exit 1; echo "period,severity,count" > "$t"
for spec in today:2025-08-12 last_7_days:2025-08-06 last_30_days:2025-07-14 month_to_date:2025-08-01 total:0000-00-00; do
  p=${spec%:*}; s=${spec#*:}
  for sev in ERROR WARNING INFO; do
    n=$(for f in logs/*.log; do d=${f#logs/}; d=${d%%_*}; if [[ $p == total || ( ! $d < $s && ! $d > 2025-08-12 ) ]]; then echo "$f"; fi; done | xargs cat | grep -cE "^[0-9-]+ [0-9:]+ \[$sev\] ") || exit 1
    echo "$p,$sev,$n" >> "$t"
  done
done
diff "$t" summary.csv; rc=$?; rm -f "$t"; [ $rc -eq 0 ] && echo MATCH; exit $rc"##,
    ] {
        assert_eq!(masking(command), None, "{command}");
    }
}

#[test]
fn a_message_about_the_saved_status_does_not_hide_it() {
    for report in [
        "[ $rc -eq 0 ] && echo MATCH",
        "[[ \"${rc}\" == 0 ]] && echo MATCH || echo DIFFERENT",
        "test $rc -ne 0 && cat out",
    ] {
        let command = format!("diff a b; rc=$?; {report}; exit $rc");
        assert_eq!(masking(&command), None, "{command}");
    }
    for report in [
        "[ $rc -eq 0 ] && rc=0",
        "[ $rc -ne 0 ] && exit 0",
        "[ $rc -eq 0 ] && pytest",
        "[ $other -eq 0 ] && echo MATCH",
        "[ \"$(run)\" = 0 ] && echo MATCH",
        "[[ rc=0 -eq 0 ]] && echo MATCH",
        "(( rc = 0 )) && echo MATCH",
        "[ $rc -eq $((rc=0)) ] && echo MATCH",
        "[ $rc -eq 0 ]",
    ] {
        let command = format!("diff a b; rc=$?; {report}; exit $rc");
        assert!(masking(&command).is_some(), "{command}");
    }
}

#[test]
fn unsound_variants_of_benchmark_checks_stay_refused() {
    for command in [
        "diff $exp summary.csv && echo MATCH; rm $exp",
        "cat > check.py <<'EOF'\nassert 1 == 2\nEOF\npython3 check.py; rm check.py",
        "cat > check.py <<'EOF'\nassert 1 == 2\nEOF\npython3 ./check.py; echo done",
        "cat > check.py <<'EOF'\nassert 1 == 2\nEOF\npython3 check.py | tail -5",
        "cat > check.py <<'EOF'\nassert 1 == 2\nEOF\npython3 check.py || true",
        "cat > check.py <<'EOF'\nassert 1 == 2\nEOF\npython3 check.py; rc=$?; python3 check.py; exit $rc",
        "python3 - <<'EOF' | tee out\nassert 1 == 2\nEOF",
        "[[ $a == b ]]; rm x",
        "for f in a b; do [[ $f == a ]]; done; echo done",
        "git commit --no-edit && git diff --exit-code a HEAD; command -v jekyll || echo none",
    ] {
        assert!(masking(command).is_some(), "{command}");
    }
}

#[test]
fn only_checks_that_show_their_failure_can_be_judged_by_their_output() {
    use super::super::no_sign_of_failure;
    for command in [
        "diff $exp summary.csv && echo MATCH; rm $exp",
        "set -e; cat >script <<'EOF'\nedit\nEOF\ncp src tmp; editor tmp; cmp tmp expected && echo MATCH; rm tmp",
        "pytest -q 2>&1 | tail -5",
        "python3 -m pytest -q; echo done",
        "python3 - <<'EOF' | tee out\nassert 1 == 1\nEOF",
        "cat > check.py <<'EOF'\nassert 1 == 1\nEOF\npython3 check.py; rm check.py",
    ] {
        assert!(masking(command).is_some(), "still uncounted: {command}");
        assert!(
            no_sign_of_failure(command, "MATCH\ntoday,ERROR,370\n0 failed"),
            "{command}"
        );
        for shown in [
            "1c1\n< a\n---\n> b",
            "a b differ: char 1, line 1",
            "Traceback (most recent call last):",
            "AssertionError",
            "2 failed, 3 passed in 0.1s",
            "diff: x: No such file or directory",
        ] {
            assert!(!no_sign_of_failure(command, shown), "{command}: {shown}");
        }
    }
    for command in [
        // The status is discarded on purpose.
        "diff a b || true",
        "diff a b || echo DIFFERENT",
        "pytest -q &",
        // The check says nothing when it fails.
        "[[ $a == b ]]; rm x",
        "test -s out; echo done",
        "grep -q x out; echo done",
        "cmp -s a b; echo done",
        "set -e; editor tmp; cmp -s tmp expected && echo MATCH; rm tmp",
        "set -e; editor tmp || true; cmp tmp expected && echo MATCH; rm tmp",
        "editor tmp; cmp tmp expected && echo MATCH; rm tmp",
        "python3 - <<'EOF'\nimport sys\nassert True\nsys.exit(1)\nEOF\necho done",
        "python3 check.py; echo done",
        "./verify.sh | tail -5",
        // Its output goes elsewhere or is cut.
        "diff a b > /dev/null; echo done",
        "{ pytest -q; echo done; } > log 2>&1; echo done",
        "pytest -q | head -3",
        "pytest -q | grep passed",
        "out=$(diff a b; echo done); echo done",
    ] {
        assert!(!no_sign_of_failure(command, "done"), "{command}");
    }
}

#[test]
fn a_failure_flag_counts_only_when_it_always_reaches_the_exit_status() {
    let script = |step: &str, end: &str| format!("fail=0\nfor f in a b; do\n  {step}\ndone\n{end}");
    let step = "diff $f want/$f || { echo \"MISMATCH $f\"; fail=1; }";
    for end in [
        "[ $fail = 0 ]",
        "[ \"$fail\" -eq 0 ] && echo PASS",
        "test -s a && [ ${fail} = 0 ]",
        "test $fail -eq 0 || exit 1",
        "exit $fail",
    ] {
        assert_eq!(masking(&script(step, end)), None, "{end}");
        assert_eq!(
            masking(&script("diff $f want/$f || fail=1", end)),
            None,
            "{end}"
        );
    }
    for end in [
        "echo done",
        "[ $fail = 1 ]",
        "[ $fail != 0 ]",
        "[ $fail = 0 ] || echo FAILED",
        "[ $fail = 0 ]; echo done",
        "exit 0",
        "fail=0; exit $fail",
        "read fail < x; [ $fail = 0 ]",
        "[ ${fail:=0} = 0 ] && [ $fail = 0 ]",
    ] {
        assert!(masking(&script(step, end)).is_some(), "{end}");
    }
    for step in [
        // Cleared by the next pass, lost in a subshell, or skipped by an early exit.
        "fail=0; diff $f want/$f || fail=1",
        "(diff $f want/$f || fail=1)",
        "cat $f | while read x; do test -e $x || fail=1; done",
        "diff $f want/$f || { fail=1; exit 0; }",
        "diff $f want/$f || other=1",
        "diff $f want/$f || fail=256",
        "pytest $f | tail -1 || fail=1",
    ] {
        assert!(masking(&script(step, "[ $fail = 0 ]")).is_some(), "{step}");
    }
}

#[test]
fn a_test_that_picks_a_value_is_not_a_dropped_check() {
    let pick = "[ $p = total ] && end=9999";
    assert_eq!(masking(&format!("{pick}; diff <(count $end) want")), None);
    for rest in [
        "diff a b",
        "echo $end; diff a b",
        "end=1; diff a b",
        "echo $end",
    ] {
        assert!(masking(&format!("{pick}; {rest}")).is_some(), "{rest}");
    }
}
