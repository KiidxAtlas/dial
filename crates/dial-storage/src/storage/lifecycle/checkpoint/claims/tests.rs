use super::*;

#[test]
fn claims_are_bounded_newest_first_and_survive_reopening() {
    let state = tempfile::tempdir().unwrap();
    let dir = state.path().join("one");
    fs::create_dir(&dir).unwrap();
    let mut claims = Claims::default();
    let now = millis(SystemTime::now());
    for index in 0..MAX_CLAIMS as u64 + 5 {
        claims.0.insert(
            format!("/p/{index:05}"),
            Claim {
                open: None,
                wrote: Some((now - 10_000 + index, "absent".into())),
            },
        );
    }
    let stale = now - MAX_AGE.as_millis() as u64 - 1_000;
    claims.0.insert(
        "/p/stale".into(),
        Claim {
            open: Some(stale),
            wrote: None,
        },
    );
    claims.publish(&dir);
    let kept = Claims::load(&dir).0;
    assert_eq!(kept.len(), MAX_CLAIMS);
    assert!(!kept.contains_key("/p/00004") && kept.contains_key("/p/00005"));
    assert!(!kept.contains_key("/p/stale"));
}

#[test]
fn a_damaged_record_is_ignored() {
    let state = tempfile::tempdir().unwrap();
    let (one, two) = (state.path().join("one"), state.path().join("two"));
    fs::create_dir(&one).unwrap();
    fs::create_dir(&two).unwrap();
    fs::write(two.join(FILE), "{not json").unwrap();
    assert!(Claims::load(&two).0.is_empty());
    let since = SystemTime::now();
    assert!(!OtherWrites::since(&one, since).explain(&state.path().join("file")));
}
