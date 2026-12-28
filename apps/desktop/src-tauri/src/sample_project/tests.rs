use super::{FILES, create};
use std::fs;

#[test]
fn sample_is_created_once_and_never_replaces_other_files() {
    let home = tempfile::tempdir().unwrap();
    let sample = create(home.path()).unwrap();
    assert_eq!(sample, home.path().join("dial-sample"));
    assert_eq!(fs::read_dir(&sample).unwrap().count(), FILES.len());

    fs::write(sample.join("prices.js"), "changed").unwrap();
    assert_eq!(create(home.path()).unwrap(), sample);
    assert_eq!(
        fs::read_to_string(sample.join("prices.js")).unwrap(),
        "changed"
    );

    let other = tempfile::tempdir().unwrap();
    let taken = other.path().join("dial-sample");
    fs::create_dir(&taken).unwrap();
    fs::write(taken.join("README.md"), "# Mine").unwrap();
    assert_eq!(
        create(other.path()).unwrap(),
        other.path().join("dial-sample-2")
    );
    assert_eq!(
        fs::read_to_string(taken.join("README.md")).unwrap(),
        "# Mine"
    );
    assert!(create(&other.path().join("missing")).is_err());
}
