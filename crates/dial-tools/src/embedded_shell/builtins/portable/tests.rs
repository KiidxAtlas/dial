use crate::embedded_shell::builtins::tests::run;
use std::fs;
use tempfile::TempDir;

#[test]
fn date_utc_formats_and_declines_local_default() {
    let dir = TempDir::new().unwrap();
    let (code, out, err) = run(super::date, dir.path(), &["-u", "+%Y-%m-%dT%H:%M:%SZ"], "");
    assert_eq!(code, 0, "{err}");
    assert!(out.trim().ends_with('Z'), "{out}");
    assert_eq!(out.trim().len(), 20, "{out}");

    let (code, _, _) = run(super::date, dir.path(), &["+%s"], "");
    assert_eq!(code, 0);
    // Declines unsupported flag cleanly (exit 2 when no PATH fallback in unit harness).
    let (code, _, _) = run(super::date, dir.path(), &["-d", "yesterday"], "");
    assert_eq!(code, 2);
}

#[test]
fn stat_formats_and_declines_unknown_flags() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("a.txt"), "hello").unwrap();
    let (code, out, err) = run(super::stat, dir.path(), &["-c", "%n:%s:%F", "a.txt"], "");
    assert_eq!(code, 0, "{err}");
    assert_eq!(out.trim(), "a.txt:5:regular file");

    let (code, out, err) = run(super::stat, dir.path(), &["a.txt"], "");
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("Size: 5"), "{out}");

    let (code, _, _) = run(super::stat, dir.path(), &["-f", "%z", "a.txt"], "");
    assert_eq!(code, 2);
}

#[test]
fn diff_unified_brief_and_whitespace() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("a.txt"), "one\ntwo\nthree\n").unwrap();
    fs::write(dir.path().join("b.txt"), "one\ntwo\nthree\n").unwrap();
    fs::write(dir.path().join("c.txt"), "one\nTWO\nthree\n").unwrap();
    fs::write(dir.path().join("d.txt"), "one\ntwo   \nthree\n").unwrap();

    let (code, out, _) = run(super::diff, dir.path(), &["-u", "a.txt", "b.txt"], "");
    assert_eq!(code, 0);
    assert!(out.is_empty());

    let (code, out, _) = run(super::diff, dir.path(), &["-u", "a.txt", "c.txt"], "");
    assert_eq!(code, 1);
    assert!(out.contains("-two\n+TWO\n"), "{out}");

    let (code, out, _) = run(super::diff, dir.path(), &["-q", "a.txt", "c.txt"], "");
    assert_eq!(code, 1);
    assert_eq!(out.trim(), "Files a.txt and c.txt differ");

    let (code, _, _) = run(super::diff, dir.path(), &["-b", "a.txt", "d.txt"], "");
    assert_eq!(code, 0);
}

#[cfg(unix)]
#[test]
fn readlink_raw_and_canonical() {
    let dir = TempDir::new().unwrap();
    let target = dir.path().join("real.txt");
    let link = dir.path().join("link.txt");
    fs::write(&target, "ok").unwrap();
    std::os::unix::fs::symlink(&target, &link).unwrap();

    let (code, out, err) = run(super::readlink, dir.path(), &["link.txt"], "");
    assert_eq!(code, 0, "{err}");
    assert_eq!(out.trim(), target.display().to_string());

    let (code, out, err) = run(super::readlink, dir.path(), &["-f", "link.txt"], "");
    assert_eq!(code, 0, "{err}");
    assert_eq!(
        out.trim(),
        fs::canonicalize(&target).unwrap().display().to_string()
    );
}
