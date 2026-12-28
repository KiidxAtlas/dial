use super::*;

#[test]
fn pending_input_is_bounded_and_only_counts_for_context() {
    assert!(pending(&json!({"view":"cost"})).unwrap().is_empty());
    assert_eq!(
        pending(&json!({"view":"context","pending":["a","b"]})).unwrap(),
        vec![
            json!({"role":"user","content":"a"}),
            json!({"role":"user","content":"b"})
        ]
    );
    for bad in [
        json!({"view":"cost","pending":["a"]}),
        json!({"view":"context","pending":"a"}),
        json!({"view":"context","pending":[1]}),
        json!({"view":"context","pending":vec!["x"; 65]}),
        json!({"view":"context","pending":["x".repeat(MAX_PENDING_BYTES + 1)]}),
    ] {
        assert!(pending(&bad).is_err(), "{bad}");
    }
}

#[test]
fn a_tool_selects_one_schema_only_in_the_schemas_view() {
    assert_eq!(tool(&json!({"view":"schemas"})).unwrap(), None);
    assert_eq!(
        tool(&json!({"view":"schemas","tool":"read"})).unwrap(),
        Some("read")
    );
    for bad in [
        json!({"view":"tools","tool":"read"}),
        json!({"view":"schemas","tool":""}),
        json!({"view":"schemas","tool":1}),
    ] {
        assert!(tool(&bad).is_err(), "{bad}");
    }
}
