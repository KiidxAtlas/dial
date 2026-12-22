use super::{Mask, masking};

const COMPARE: &str = r#"[ "$exp" = "$act" ] && echo MATCH || { echo MISMATCH; diff <(echo "$exp") <(echo "$act"); exit 1; }"#;

#[test]
fn mismatch_diagnostics_do_not_mask_an_unconditional_failure() {
    for command in [
        COMPARE,
        r#"test "$exp" = "$act" && echo MATCH || { echo MISMATCH; diff expected actual; exit 1; }"#,
        "test -e file || { diff -u expected actual; exit 2; }; echo done",
    ] {
        assert_eq!(masking(command), None, "{command}");
    }
    for body in [
        "diff expected actual; exit 0",
        "diff expected actual; exit 256",
        "diff expected actual; exit $status",
        "diff expected actual; exit 1 2",
        "exit 0; diff expected actual; exit 1",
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
