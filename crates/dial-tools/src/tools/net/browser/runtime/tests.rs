use super::*;

#[test]
fn manifest_is_pinned_to_exact_versions() {
    assert!(PACKAGE.contains("\"playwright-core\": \"1.64.0\""));
    assert!(PACKAGE.contains("\"@mozilla/readability\": \"0.6.0\""));
    assert!(LOCK.contains("playwright-core@1.64.0"));
    assert!(LOCK.contains("@mozilla/readability@0.6.0"));
}

#[test]
fn browser_lockfile_is_readable_by_the_minimum_supported_bun() {
    // Bun 1.3.14 rejects lockfile version 2 before installing anything.
    let version = LOCK
        .lines()
        .find_map(|line| line.trim().strip_prefix("\"lockfileVersion\": "));
    assert_eq!(version, Some("1,"));
}

#[test]
fn digest_dir_is_stable_and_hex() {
    let first = digest_dir();
    assert_eq!(first, digest_dir());
    assert_eq!(first.len(), 16);
    assert!(first.bytes().all(|b| b.is_ascii_hexdigit()));
}

#[test]
fn layout_points_at_playwright_and_readability_inside_node_modules() {
    let runtime = layout(Path::new("/cache/r"));
    assert_eq!(
        runtime.entry,
        Path::new("/cache/r/node_modules/playwright-core/index.js")
    );
    assert_eq!(
        runtime.readability,
        Path::new("/cache/r/node_modules/@mozilla/readability/Readability.js")
    );
    assert_eq!(runtime.browsers, Path::new("/cache/r/browsers"));
}

#[test]
fn provision_cached_dependencies_offline_without_private_chromium() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = layout(dir.path());
    for path in [&runtime.entry, &runtime.cli, &runtime.readability] {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "// cached dependency").unwrap();
    }
    assert!(!runtime.browsers.exists());
    // Configured Chromium and CDP startup both provision these same dependencies only.
    let provisioned = provision_at(dir.path(), &AtomicBool::new(false), || {
        panic!("cached dependencies must not need Bun")
    })
    .unwrap();
    assert_eq!(provisioned.entry, runtime.entry);
    assert!(!runtime.browsers.exists());
}

#[test]
fn chromium_download_forwards_proxy_and_ca_but_not_ambient_secrets_or_node_options() {
    let env = download_env(|key| match key {
        "https_proxy" | "NO_PROXY" | "NODE_EXTRA_CA_CERTS" | "NODE_OPTIONS" | "OPENAI_API_KEY" => {
            Some(key.into())
        }
        _ => None,
    });
    let mut keys: Vec<_> = env.into_iter().map(|(key, _)| key).collect();
    keys.sort_unstable();
    assert_eq!(keys, ["NODE_EXTRA_CA_CERTS", "NO_PROXY", "https_proxy"]);
}

#[test]
fn cache_only_prerequisites_never_create_missing_dependencies() {
    let dir = tempfile::tempdir().unwrap();
    assert!(
        cached_at(dir.path())
            .unwrap_err()
            .contains("installation is disabled")
    );
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    let runtime = layout(dir.path());
    for path in [&runtime.entry, &runtime.cli, &runtime.readability] {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "// existing runtime").unwrap();
    }
    assert_eq!(cached_at(dir.path()).unwrap().entry, runtime.entry);
    assert!(!dir.path().join("package.json").exists());
    assert!(!runtime.browsers.exists());
}

#[test]
fn provisioning_spawn_error_names_only_the_failing_program() {
    let dir = tempfile::tempdir().unwrap();
    let mut command = Command::new(dir.path().join("missing-bun"));
    command.arg("private-arg").env("PRIVATE", "private-env");
    let error = run_bounded(
        command,
        INSTALL_CAP,
        &AtomicBool::new(false),
        "dependency setup",
    )
    .unwrap_err();
    assert!(error.contains("missing-bun"));
    assert!(!error.contains("private-arg") && !error.contains("private-env"));
}

#[test]
fn missing_bun_stops_provisioning_with_the_setup_command() {
    let dir = tempfile::tempdir().unwrap();
    let error = provision_at(dir.path(), &AtomicBool::new(false), || {
        Err(bun_unavailable("declined"))
    })
    .unwrap_err();
    assert!(error.contains("/setup bun yes"), "{error}");
    assert!(error.contains("declined"), "{error}");
    assert!(!layout(dir.path()).entry.exists());
}

#[cfg(unix)]
#[test]
fn bun_source_prefers_override_then_path_then_dial_install_else_installs() {
    use crate::setup::deps::{Env, install_dir};
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let user = dir.path().join("user");
    let path_dir = dir.path().join("path");
    let fake = |path: &Path| {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "#!/bin/sh\necho 1.3.14\n").unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    };
    let env = Env {
        path: vec![path_dir.clone()],
        user_dir: user.clone(),
    };
    assert_eq!(bun_source(None, &env), BunSource::Install);
    assert_eq!(bun_source(Some("".into()), &env), BunSource::Install);
    assert_eq!(
        bun_source(Some("/opt/bun".into()), &env),
        BunSource::Ready("/opt/bun".into())
    );
    fake(&path_dir.join("bun"));
    std::fs::write(path_dir.join("bun"), "#!/bin/sh\necho 1.2.0\n").unwrap();
    assert_eq!(bun_source(None, &env), BunSource::Install);
    // An outdated PATH install falls back to Dial's managed install.
    let private = install_dir(&user, "bun").join("node_modules/.bin/bun");
    fake(&private);
    assert_eq!(bun_source(None, &env), BunSource::Ready(private));
    // A compatible PATH install wins over Dial's managed install.
    fake(&path_dir.join("bun"));
    assert_eq!(
        bun_source(None, &env),
        BunSource::Ready(path_dir.join("bun"))
    );
}

#[cfg(unix)]
#[test]
fn update_reprovisions_only_the_private_manifest_with_its_existing_owners() {
    use crate::setup::deps::Env;
    use std::{fs, os::unix::fs::PermissionsExt};
    let root = tempfile::tempdir().unwrap();
    let cache = root.path().join("cache");
    let bin = root.path().join("bin");
    let env = Env {
        path: vec![bin.clone()],
        user_dir: root.path().join("user"),
    };
    let old = cache.join(manifest_digest("old manifest", "old lock"));
    let old_runtime = layout(&old);
    fs::create_dir_all(old_runtime.cli.parent().unwrap()).unwrap();
    fs::write(old.join("package.json"), "old manifest").unwrap();
    fs::write(old.join("bun.lock"), "old lock").unwrap();
    let browser_manifest = r#"{"browsers":[{"name":"chromium","revision":"1234"}]}"#;
    fs::write(
        old_runtime.cli.with_file_name("browsers.json"),
        browser_manifest,
    )
    .unwrap();
    let chromium = old_runtime.browsers.join("chromium-1234");
    fs::create_dir_all(&chromium).unwrap();
    fs::write(chromium.join("INSTALLATION_COMPLETE"), "").unwrap();
    assert!(
        matches!(update_state_at(&cache, &env, None), Some(UpdateState::Blocked(detail)) if detail.contains("Bun"))
    );
    fs::create_dir_all(&bin).unwrap();
    let fake = |name: &str, script: &str| {
        let path = bin.join(name);
        fs::write(&path, script).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    };
    fake(
        "bun",
        &format!(
            r#"#!/bin/sh
[ "$1" = '--version' ] && {{ echo 1.3.14; exit 0; }}
[ "$*" = 'install --frozen-lockfile --ignore-scripts' ] || exit 2
[ -f package.json ] && [ -f bun.lock ] || exit 3
/bin/mkdir -p node_modules/playwright-core node_modules/@mozilla/readability
: > node_modules/playwright-core/index.js
: > node_modules/playwright-core/cli.js
: > node_modules/@mozilla/readability/Readability.js
printf '%s' '{browser_manifest}' > node_modules/playwright-core/browsers.json
"#
        ),
    );
    fake(
        "node",
        r#"#!/bin/sh
[ "$1" = '--version' ] && { echo v22.0.0; exit 0; }
[ "$2 $3" = 'install chromium' ] || exit 2
/bin/mkdir -p "$PLAYWRIGHT_BROWSERS_PATH/chromium-1234"
: > "$PLAYWRIGHT_BROWSERS_PATH/chromium-1234/INSTALLATION_COMPLETE"
"#,
    );
    let Some(UpdateState::Available(plan)) = update_state_at(&cache, &env, None) else {
        panic!("expected an update for old browser runtime");
    };
    assert_eq!(plan.destination, cache.join(digest_dir()));
    assert!(!plan.destination.exists(), "review is read-only");
    plan.apply_at(&layout(&plan.destination), &AtomicBool::new(false))
        .unwrap();
    assert!(
        matches!(update_state_at(&cache, &env, None), Some(UpdateState::Current(path)) if path == plan.destination)
    );
    assert!(
        old_runtime
            .browsers
            .join("chromium-1234/INSTALLATION_COMPLETE")
            .is_file()
    );
}
