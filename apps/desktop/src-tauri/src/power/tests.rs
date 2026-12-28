use super::*;

fn supply(kind: &str, online: Option<bool>, discharging: bool) -> Supply {
    Supply {
        kind: kind.into(),
        online,
        discharging,
    }
}

#[test]
fn macos_reports_name_the_current_source() {
    for (report, expected) in [
        (
            "Now drawing from 'AC Power'\n -InternalBattery-0 80%; charging",
            Some(false),
        ),
        (
            "Now drawing from 'Battery Power'\n -InternalBattery-0 80%; discharging",
            Some(true),
        ),
        ("", None),
    ] {
        assert_eq!(from_pmset(report), expected, "{report}");
    }
}

#[test]
fn linux_supplies_prefer_an_online_adapter_and_need_a_battery() {
    let battery = || supply("Battery", None, true);
    assert_eq!(
        from_supplies(&[supply("Mains", Some(true), false), battery()]),
        Some(false)
    );
    assert_eq!(
        from_supplies(&[supply("Mains", Some(false), false), battery()]),
        Some(true)
    );
    assert_eq!(
        from_supplies(&[supply("Battery", None, false)]),
        Some(false)
    );
    assert_eq!(from_supplies(&[]), None);
    assert_eq!(from_supplies(&[supply("Mains", Some(false), false)]), None);
}

#[test]
fn windows_line_status_keeps_unknown_apart() {
    assert_eq!(
        [0, 1, 255].map(from_ac_line),
        [Some(true), Some(false), None]
    );
}
