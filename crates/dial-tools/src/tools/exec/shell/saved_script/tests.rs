use super::*;

fn workspace() -> (tempfile::TempDir, Workspace) {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join(SCRATCH_DIR)).unwrap();
    let ws = Workspace::new(dir.path()).unwrap();
    (dir, ws)
}

fn long_body() -> String {
    format!(
        "value = '$HOME'\n{}print(value)\n",
        "# padding line\n".repeat(80)
    )
}

#[test]
fn a_long_quoted_heredoc_is_saved_exactly_and_never_replaces_an_edited_copy() {
    let (_dir, ws) = workspace();
    let body = long_body();
    let command = format!("\npython3 - << 'EOF'\n{body}EOF\n");
    let saved = save(&ws, &command, false).unwrap();
    assert_eq!(saved.rerun, format!("python3 - < {}", saved.path));
    let file = ws.root().join(&saved.path);
    assert_eq!(fs::read_to_string(&file).unwrap(), body);
    fs::write(&file, "edited").unwrap();
    assert_eq!(save(&ws, &command, false), None);
    assert_eq!(fs::read_to_string(&file).unwrap(), "edited");
}

#[cfg(unix)]
#[test]
fn another_working_directory_gets_an_absolute_path() {
    let (_dir, ws) = workspace();
    let body = long_body();
    let saved = save(&ws, &format!("cd sub && python3 <<\"PY\"\n{body}PY"), false).unwrap();
    let path = ws.root().join(&saved.path);
    assert!(saved.rerun.starts_with("cd sub && python3 < "), "{saved:?}");
    assert!(saved.rerun.contains(path.to_str().unwrap()), "{saved:?}");
}

#[test]
fn python_stdin_flags_survive_the_rerun() {
    for launch in ["python3 -u -", "python -B", "python3\t-B -u  -"] {
        let (_dir, ws) = workspace();
        let body = long_body();
        let command = format!("{launch} <<\t'PY'\n{body}PY");
        let saved = save(&ws, &command, false).unwrap();
        assert_eq!(saved.rerun, format!("{launch} < {}", saved.path));
        assert_eq!(python_body(&command), Some(body.as_str()));
    }
}

#[test]
fn python_diagnostics_accept_short_scripts_but_not_other_interpreters() {
    assert_eq!(
        python_body("python - <<'PY'\nprint(1)\nPY"),
        Some("print(1)\n")
    );
    assert_eq!(python_body("node <<'JS'\nprint(1)\nJS"), None);
}

#[test]
fn other_shapes_short_scripts_and_credentials_are_not_saved() {
    let (_dir, ws) = workspace();
    let body = long_body();
    let key = format!(
        "-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----\n",
        "A".repeat(64)
    );
    assert_eq!(
        python_body(&format!("python3 - <<'EOF'\n{body}{key}EOF")),
        None
    );
    for command in [
        format!("python3 - <<EOF\n{body}EOF"),
        format!("python3 -c <<'EOF'\n{body}EOF"),
        format!("python3 -u script.py <<'EOF'\n{body}EOF"),
        format!("sh -u <<'EOF'\n{body}EOF"),
        format!("python3 - <<'EOF'\n{body}EOF\necho done"),
        format!("python3 - <<'EOF'\n{body}EOF\nrm x\nEOF"),
        format!("python3 - <<'EOF' | tail\n{body}EOF"),
        format!("cat <<'EOF'\n{body}EOF"),
        "python3 - <<'EOF'\nprint(1)\nEOF".to_owned(),
        format!("python3 - <<'EOF'\n{body}{key}EOF"),
    ] {
        assert_eq!(
            save(&ws, &command, false),
            None,
            "{}",
            &command[..40.min(command.len())]
        );
    }
    assert!(!ws.root().join(SCRATCH_DIR).join(DIRECTORY).exists());
}

#[test]
fn old_scripts_are_pruned_but_other_files_stay() {
    let (_dir, ws) = workspace();
    let directory = ws.root().join(SCRATCH_DIR).join(DIRECTORY);
    fs::create_dir(&directory).unwrap();
    fs::write(directory.join("mine.py"), "x").unwrap();
    for index in 0..MAX_FILES + 3 {
        let body = format!("# {index}\n{}", long_body());
        save(&ws, &format!("python3 - <<'EOF'\n{body}EOF"), false).unwrap();
    }
    assert_eq!(fs::read_dir(&directory).unwrap().count(), MAX_FILES + 1);
    assert!(directory.join("mine.py").exists());
}

#[cfg(unix)]
#[test]
fn a_linked_script_directory_is_refused() {
    let (_dir, ws) = workspace();
    let outside = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(outside.path(), ws.root().join(SCRATCH_DIR).join(DIRECTORY))
        .unwrap();
    assert_eq!(
        save(
            &ws,
            &format!("python3 - <<'EOF'\n{}EOF", long_body()),
            false
        ),
        None
    );
    assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);
}
