use super::*;

#[test]
fn arduino_upload_rebuilds_the_current_sketch() {
    let dir = folder(&[("blink.ino", "")]);
    let (_, template) = job_template(describe(dir.path(), None), true, None).unwrap();
    assert_eq!(
        fill(&template, Some("COM4")).unwrap(),
        "arduino-cli compile --upload -p COM4 ."
    );
}

#[test]
fn only_the_reviewed_template_can_run() {
    let dir = folder(&[]);
    let project = || {
        describe(
            dir.path(),
            Some(Commands {
                build: "make".into(),
                upload: "flash {port}".into(),
            }),
        )
    };
    for (upload, current, stale) in [
        (false, "make", "make all"),
        (true, "flash {port}", "flash COM4"),
    ] {
        assert!(job_template(project(), upload, Some(stale)).is_err());
        assert_eq!(
            job_template(project(), upload, Some(current)).unwrap().1,
            current
        );
    }
}
