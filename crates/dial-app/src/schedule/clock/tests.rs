use super::*;

fn words(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| (*value).to_owned()).collect()
}

fn la() -> TimeZone {
    TimeZone::get("America/Los_Angeles").unwrap()
}

/// Unix seconds of a Los Angeles wall-clock time.
fn local(text: &str) -> u64 {
    let dt: jiff::civil::DateTime = text.parse().unwrap();
    dt.to_zoned_datetime(la()).unwrap().timestamp().as_second() as u64
}

#[test]
fn times_accept_common_spellings_and_reject_near_misses() {
    let cases = [
        ("8", "08:00"),
        ("8:30", "08:30"),
        ("08:05", "08:05"),
        ("8am", "08:00"),
        ("8:30 PM", "20:30"),
        ("12am", "00:00"),
        ("12pm", "12:00"),
        ("noon", "12:00"),
        ("midnight", "00:00"),
        ("23:59", "23:59"),
    ];
    for (input, expected) in cases {
        assert_eq!(
            parse_times(&words(&[input])).unwrap(),
            [expected],
            "{input}"
        );
    }
    for bad in ["24:00", "8:60", "13pm", "0am", "8h", "", "8:", ":30", "123"] {
        if bad.is_empty() {
            assert!(parse_times(&words(&[bad])).unwrap().is_empty());
        } else {
            assert!(parse_times(&words(&[bad])).is_err(), "{bad}");
        }
    }
    assert_eq!(
        parse_times(&words(&["18:00, 8am", "08:00"])).unwrap(),
        ["08:00", "18:00"]
    );
    let many: Vec<String> = (0..9).map(|hour| format!("{hour}:00")).collect();
    assert!(parse_times(&many).is_err());
}

#[test]
fn days_accept_groups_ranges_and_names() {
    let cases: [(&[&str], &[&str]); 7] = [
        (&["weekdays"], &["mon", "tue", "wed", "thu", "fri"]),
        (&["weekends"], &["sat", "sun"]),
        (&["mon-wed", "fri"], &["mon", "tue", "wed", "fri"]),
        (&["Thursday,tue"], &["tue", "thu"]),
        (&["daily"], &[]),
        (&["weekdays weekends"], &[]),
        (&[], &[]),
    ];
    for (input, expected) in cases {
        assert_eq!(parse_days(&words(input)).unwrap(), expected, "{input:?}");
    }
    for bad in ["fri-mon", "mo", "mondays", "funday"] {
        assert!(parse_days(&words(&[bad])).is_err(), "{bad}");
    }
}

#[test]
fn saved_values_must_be_canonical() {
    assert!(validate(&words(&["08:00"]), &words(&["mon", "fri"])).is_ok());
    assert!(validate(&[], &[]).is_ok());
    assert!(
        validate(&[], &words(&["mon"])).is_err(),
        "days without times"
    );
    assert!(validate(&words(&["8:00"]), &[]).is_err());
    assert!(validate(&words(&["08:00"]), &words(&["fri", "mon"])).is_err());
    assert!(validate(&words(&["08:00"]), &words(&["monday"])).is_err());
}

#[test]
fn a_time_is_due_once_and_only_within_the_catch_up_window() {
    let at = words(&["08:00"]);
    let tz = la();
    let created = local("2026-12-16T12:00");
    let eight = local("2026-12-17T08:00");
    // Before 8:00 nothing is due; at and after it the slot is due until it has run.
    assert_eq!(due_slot(&at, &[], created, eight - 1, &tz), None);
    assert_eq!(due_slot(&at, &[], created, eight, &tz), Some(eight));
    assert_eq!(due_slot(&at, &[], created, eight + 600, &tz), Some(eight));
    // Once the run is recorded, the same slot does not fire again.
    assert_eq!(due_slot(&at, &[], eight + 30, eight + 600, &tz), None);
    // Asleep until 13:59 still runs it; waking at 14:01 skips it instead of replaying it.
    assert_eq!(
        due_slot(&at, &[], created, eight + CATCH_UP_SECS, &tz),
        Some(eight)
    );
    assert_eq!(
        due_slot(&at, &[], created, eight + CATCH_UP_SECS + 60, &tz),
        None
    );
    // A slot just before midnight is still found the next morning.
    let late = words(&["23:30"]);
    let slot = local("2026-12-16T23:30");
    assert_eq!(
        due_slot(&late, &[], created, local("2026-12-17T01:00"), &tz),
        Some(slot)
    );
    // A slot before the schedule existed never runs.
    assert_eq!(due_slot(&at, &[], eight + 1, eight + 60, &tz), None);
}

#[test]
fn days_limit_due_and_next_slots() {
    let at = words(&["08:00"]);
    let weekdays = words(&["mon", "tue", "wed", "thu", "fri"]);
    let tz = la();
    // 2026-12-19 is a Saturday.
    let saturday = local("2026-12-19T08:00");
    assert_eq!(due_slot(&at, &weekdays, 0, saturday + 60, &tz), None);
    assert_eq!(
        next_slot(&at, &weekdays, saturday, &tz),
        Some(local("2026-12-21T08:00"))
    );
    assert_eq!(
        next_slot(
            &words(&["08:00", "18:00"]),
            &[],
            local("2026-12-17T09:00"),
            &tz
        ),
        Some(local("2026-12-17T18:00"))
    );
    assert_eq!(next_slot(&[], &[], saturday, &tz), None);
}

#[test]
fn daylight_saving_keeps_the_wall_clock_time() {
    let tz = la();
    let at = words(&["08:00"]);
    // 2027-03-14 springs forward; 8:00 is still 8:00 local, 23 hours after the previous one.
    let before = local("2027-03-13T08:00");
    let after = next_slot(&at, &[], before, &tz).unwrap();
    assert_eq!(after, local("2027-03-14T08:00"));
    assert_eq!(after - before, 23 * 3600);
    // A time inside the skipped hour still runs that day, at the shifted wall time.
    let skipped = next_slot(&words(&["02:30"]), &[], before, &tz).unwrap();
    assert_eq!(skipped, local("2027-03-14T03:30"));
}

#[test]
fn descriptions_name_day_groups() {
    assert_eq!(describe(&words(&["08:00"]), &[]), "at 08:00");
    assert_eq!(
        describe(
            &words(&["08:00"]),
            &words(&["mon", "tue", "wed", "thu", "fri"])
        ),
        "at 08:00 on weekdays"
    );
    assert_eq!(
        describe(&words(&["08:00", "18:00"]), &words(&["sat", "sun"])),
        "at 08:00, 18:00 on weekends"
    );
}
