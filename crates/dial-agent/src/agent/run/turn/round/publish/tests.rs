use super::{elapsed_note, format_elapsed};

#[test]
fn outcome_receipts_keep_only_recognized_fields() {
    use super::{ToolOutput, outcome_receipt};
    use serde_json::json;
    let mut error = ToolOutput::err("failed");
    error.data = Some(
        json!({"call_form":{"kind":"invalid_arguments","executed":false,"problem":"details"}}),
    );
    assert_eq!(
        outcome_receipt("eval", &error).unwrap(),
        json!({"call_form":{"kind":"invalid_arguments","executed":false}})
    );
    error.data = Some(json!({"error_kind":"provider_unavailable","text":"details"}));
    assert_eq!(
        outcome_receipt("web_search", &error).unwrap(),
        json!({"error_kind":"provider_unavailable"})
    );
    assert!(outcome_receipt("read", &error).is_none());
    let accepted = ToolOutput::structured(json!({"expected_exit_codes":[0,1],"stdout":"details"}));
    assert_eq!(
        outcome_receipt("bash", &accepted).unwrap(),
        json!({"expected_exit_codes":[0,1]})
    );
}

#[test]
fn variable_duration_tools_report_even_quick_calls_except_compact_successes() {
    assert_eq!(
        elapsed_note("eval", 0.42, false).as_deref(),
        Some("\n[elapsed 0.4s]")
    );
    assert_eq!(
        elapsed_note("bash", 246.2, false).as_deref(),
        Some("\n[elapsed 4m06s]")
    );
    assert_eq!(elapsed_note("bash", 4.99, true), None);
    assert_eq!(
        elapsed_note("bash", 5.0, true),
        elapsed_note("bash", 5.0, false)
    );
    assert!(elapsed_note("bash", 5.0, true).is_some());
}

#[test]
fn other_tools_report_elapsed_time_only_when_slow() {
    assert_eq!(elapsed_note("read", 0.3, false), None);
    assert_eq!(elapsed_note("grep", 4.9, false), None);
    assert_eq!(
        elapsed_note("grep", 12.0, false).as_deref(),
        Some("\n[elapsed 12s]")
    );
}

#[test]
fn shared_or_unmeasured_results_carry_no_time() {
    assert_eq!(elapsed_note("eval", 0.0, false), None);
    assert_eq!(elapsed_note("eval", f64::NAN, false), None);
}

#[test]
fn elapsed_time_formats_by_magnitude() {
    assert_eq!(format_elapsed(5.6), "5.6s");
    assert_eq!(format_elapsed(9.96), "10s");
    assert_eq!(format_elapsed(59.4), "59s");
    assert_eq!(format_elapsed(60.0), "1m00s");
    assert_eq!(format_elapsed(3725.0), "1h02m");
}
