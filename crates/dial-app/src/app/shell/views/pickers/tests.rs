use super::*;

#[test]
fn only_yolo_rows_state_their_risk() {
    for &value in Approval::NAMES {
        let mode: Approval = serde_json::from_value(serde_json::json!(value)).unwrap();
        let detail = approval_detail(value, mode);
        assert!(detail.starts_with(value), "{detail}");
        assert_eq!(detail.contains("RISK:"), mode == Approval::Yolo, "{detail}");
    }
}

#[test]
fn read_only_permission_picker_offers_only_inspection() {
    let rules = || vec![pick("1", "saved rule", false)];
    let read = permission_picker(1, rules(), false, false, false).unwrap();
    assert_eq!(read.items.len(), 1);
    assert_eq!(read.items[0].value, "1");
    assert!(read.remove.is_none());
    assert!(permission_picker(1, rules(), true, false, false).is_none());
    let writable = permission_picker(1, rules(), false, true, true).unwrap();
    assert_eq!(writable.items.len(), 3);
    assert_eq!(writable.remove, Some("remove"));
}
