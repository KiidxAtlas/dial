use super::*;

#[test]
fn recorded_check_rows_are_redacted_and_keep_their_shape() {
    let secret = "sk-test-0123456789abcdef";
    let mut redacted = json!([{
        "name": "fmt",
        "status": "failed",
        "evidence_ref": "artifact://abc",
        "note": format!("Authorization: Bearer {secret}"),
        "nested": {"tail": format!("Authorization: Bearer {secret}")},
    }]);
    let count = redact_value(&mut redacted);
    let text = redacted.to_string();
    assert!(
        count >= 2,
        "expected nested secrets to be redacted: {count}"
    );
    assert!(!text.contains(secret), "{text}");
    assert_eq!(redacted[0]["name"], "fmt");
    assert_eq!(redacted[0]["status"], "failed");
    assert_eq!(redacted[0]["evidence_ref"], "artifact://abc");
    assert!(redacted[0]["note"].is_string() && redacted[0]["nested"]["tail"].is_string());
    let mut number = json!(7);
    assert_eq!(redact_value(&mut number), 0);
    assert_eq!(number, json!(7));
}
