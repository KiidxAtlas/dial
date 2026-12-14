use super::*;

fn executable(path: &Path) -> PathBuf {
    std::fs::write(path, "").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    path.canonicalize().unwrap()
}

fn build(root: &Path, revision: u32, complete: bool) -> PathBuf {
    let dir = root.join(format!("chromium-{revision}"));
    let exe = dir.join("chrome-test").join(BUILD_EXECUTABLES[0]);
    std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
    let exe = executable(&exe);
    if complete {
        std::fs::write(dir.join(COMPLETE_MARKER), "").unwrap();
    }
    exe
}

#[test]
fn newest_complete_playwright_build_wins_over_system_browser() {
    let cache = tempfile::tempdir().unwrap();
    let private = tempfile::tempdir().unwrap();
    build(cache.path(), 1237, true);
    let newest = build(private.path(), 1248, true);
    // An interrupted download (no marker) and a headless shell are never picked.
    build(cache.path(), 1300, false);
    let shell = cache.path().join("chromium_headless_shell-1400");
    std::fs::create_dir_all(&shell).unwrap();
    std::fs::write(shell.join(COMPLETE_MARKER), "").unwrap();
    let system = executable(&cache.path().join("system-chrome.exe"));
    let roots = [private.path().to_path_buf(), cache.path().to_path_buf()];
    assert_eq!(
        find(&roots, &[system], &private.path().join("project")),
        Some(newest)
    );
}

#[test]
fn falls_back_to_first_installed_system_browser() {
    let dir = tempfile::tempdir().unwrap();
    build(dir.path(), 1300, false);
    let edge = executable(&dir.path().join("msedge.exe"));
    let workspace = dir.path().join("project");
    let roots = [dir.path().to_path_buf(), dir.path().join("missing")];
    assert_eq!(
        find(
            &roots,
            &[dir.path().join("chrome"), edge.clone()],
            &workspace
        ),
        Some(edge)
    );
    assert_eq!(find(&roots, &[dir.path().join("chrome")], &workspace), None);
}

#[cfg(unix)]
#[test]
fn non_executable_browser_does_not_block_fallback() {
    let dir = tempfile::tempdir().unwrap();
    let chrome = dir.path().join("chrome");
    std::fs::write(&chrome, "").unwrap();
    assert_eq!(find(&[], &[chrome], &dir.path().join("project")), None);
}

#[test]
fn explicit_chromium_never_silently_falls_back_to_playwright() {
    let project = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let preferred = build(cache.path(), 1237, true);
    let operator = executable(&cache.path().join("operator.exe"));
    let local = executable(&project.path().join("local.exe"));
    for (path, expected) in [
        (operator.clone(), Some(operator)),
        (cache.path().join("missing.exe"), None),
        (local, None),
    ] {
        let config = BrowserConfig {
            chromium_executable: Some(path.to_string_lossy().into_owned()),
            ..Default::default()
        };
        assert_eq!(
            installed_chromium(&config, project.path(), Some(&preferred), cache.path()),
            expected
        );
    }
}

#[cfg(unix)]
#[test]
fn path_browser_skips_links_into_the_editable_workspace() {
    let dir = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let local = executable(&project.path().join("chrome"));
    std::os::unix::fs::symlink(local, dir.path().join("google-chrome")).unwrap();
    let trusted = executable(&dir.path().join("chromium"));
    let paths = system_browsers(&[dir.path().to_owned()]);
    assert_eq!(
        find(&[], &paths, &project.path().canonicalize().unwrap()),
        Some(trusted)
    );
}
