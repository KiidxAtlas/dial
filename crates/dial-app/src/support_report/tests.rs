use super::*;

fn layout() -> (tempfile::TempDir, tempfile::TempDir, Layout) {
    let project = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let layout = Layout::with_user_dir(project.path(), home.path().to_path_buf()).unwrap();
    (project, home, layout)
}

#[test]
fn report_names_the_setup_without_paths_or_endpoints() {
    let (_project, _home, layout) = layout();
    let mut config: Config =
        toml::from_str("[endpoint]\nbase_url = \"https://private.example/v1\"\n").unwrap();
    config.provider = Some("openai".into());
    config.model = layout.project_root.join("weights").display().to_string();
    let report = text(&layout, &Ok(config));
    for expected in [
        crate::build_info::VERSION,
        "Provider: openai",
        "Model: <project>",
        "Approval setting: auto",
        "Sandbox setting: off",
        "Memory: ",
    ] {
        assert!(report.contains(expected), "{expected}: {report}");
    }
    let project = layout.project_root.display().to_string();
    for hidden in ["private.example", "Backends", project.as_str()] {
        assert!(!report.contains(hidden), "{hidden}: {report}");
    }
}

#[test]
fn unreadable_settings_are_reported_without_credentials_or_folders() {
    let (_project, _home, layout) = layout();
    let secret = format!("sk-ant-api03-{}", "aB3dE5gH7j".repeat(9));
    let error = anyhow::anyhow!(
        "{}: bad value {secret}",
        layout.user_dir.join("config.toml").display()
    );
    let report = text(&layout, &Err(error));
    assert!(
        report.contains("Settings could not be read: <dial home>"),
        "{report}"
    );
    assert!(!report.contains(&secret), "{report}");
}

#[test]
fn nested_folders_keep_their_own_label_and_a_root_is_ignored() {
    let home = Path::new("/people/ada");
    let project = Path::new("/people/ada/secret-project");
    let root = Path::new("/");
    assert_eq!(
        scrub(
            "/people/ada/secret-project/a and /people/ada/b and /tmp",
            &[
                (Some(home), "~"),
                (Some(project), "<project>"),
                (Some(root), "<root>"),
                (None, "<none>"),
            ]
        ),
        "<project>/a and ~/b and /tmp"
    );
}
