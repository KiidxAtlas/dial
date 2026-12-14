use super::*;

#[test]
fn resume_rejects_a_reused_port_and_missing_identifiers() {
    let usb = |id: &str, serial: Option<&str>| Board {
        path: "COM4".into(),
        transport: "usb",
        usb_id: Some(id.into()),
        serial_number: serial.map(str::to_owned),
        product: None,
        manufacturer: None,
        kind: None,
        hint: None,
    };
    let original = usb("2341:0043", Some("A"));
    assert!(original.same_device(&usb("2341:0043", Some("A"))));
    for replacement in [
        usb("2341:0043", Some("B")),
        usb("2341:0043", None),
        usb("2341:0044", Some("A")),
    ] {
        assert!(!original.same_device(&replacement));
    }
    let unnamed = usb("2341:0043", None);
    assert!(unnamed.same_device(&usb("2341:0043", None)));
    assert!(!unnamed.same_device(&usb("2341:0044", None)));
}
