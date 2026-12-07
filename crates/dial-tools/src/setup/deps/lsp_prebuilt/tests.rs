use super::*;
use crate::setup::deps::plan::{Blocked, plan};
use crate::setup::deps::{Env, Method, prebuilt, recipe};

/// Recipe id, its pinned release, the GitHub repository, and the platforms it must cover.
const RELEASES: &[(&str, Prebuilt, &str, &[&str])] = &[
    (
        "lua-language-server",
        LUA_LANGUAGE_SERVER,
        "LuaLS/lua-language-server",
        &[
            "darwin-arm64",
            "darwin-x64",
            "linux-x64",
            "linux-arm64",
            "win32-x64",
            "win32-arm64",
        ],
    ),
    ("zls", ZLS, "zigtools/zls", ALL),
    ("marksman", MARKSMAN, "artempyanykh/marksman", ALL),
    (
        "texlab",
        TEXLAB,
        "latex-lsp/texlab",
        &[
            "darwin-arm64",
            "darwin-x64",
            "linux-x64",
            "linux-arm64",
            "linux-x64-musl",
            "win32-x64",
            "win32-arm64",
        ],
    ),
    ("gleam", GLEAM, "gleam-lang/gleam", ALL),
    (
        "helm_ls",
        HELM_LS,
        "mrjosh/helm-ls",
        &[
            "darwin-arm64",
            "darwin-x64",
            "linux-x64",
            "linux-arm64",
            "win32-x64",
            "win32-arm64",
        ],
    ),
];

const ALL: &[&str] = &[
    "darwin-arm64",
    "darwin-x64",
    "linux-x64",
    "linux-arm64",
    "linux-x64-musl",
    "linux-arm64-musl",
    "win32-x64",
    "win32-arm64",
];

#[test]
fn every_release_is_pinned_to_its_project_and_covers_its_platforms() {
    for (id, release, repo, platforms) in RELEASES {
        let prefix = format!(
            "https://github.com/{repo}/releases/download/{}/",
            release.version
        );
        assert_eq!(release.assets.len(), platforms.len(), "{id}");
        for platform in *platforms {
            let asset = release
                .asset(platform)
                .unwrap_or_else(|| panic!("{id} has no {platform} asset"));
            assert!(asset.url.starts_with(&prefix), "{id}: {}", asset.url);
            assert_eq!(asset.sha256.len(), 64, "{id}: {}", asset.url);
            assert!(
                asset
                    .sha256
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            );
            if let Format::Binary(name) = asset.format {
                // A single-file download is saved as exactly the program the recipe expects.
                assert_eq!(name, release.binary, "{id}");
            }
            // Windows assets are Windows builds; other platforms never get an .exe or a zip.
            let windows = asset.url.ends_with(".exe") || asset.url.ends_with(".zip");
            assert_eq!(
                windows,
                platform.starts_with("win32"),
                "{id}: {}",
                asset.url
            );
        }
        let program = recipe(id).unwrap().program;
        let binary = std::path::Path::new(release.binary);
        assert_eq!(
            binary.file_stem().and_then(|s| s.to_str()),
            Some(program),
            "{id}"
        );
    }
}

#[test]
fn recipes_try_homebrew_then_the_release_then_an_explicit_hint() {
    for (id, release, _, _) in RELEASES {
        let methods = recipe(id).unwrap().methods;
        assert!(matches!(methods[0], Method::Brew(_)), "{id}");
        assert_eq!(methods[1], Method::Download(*release), "{id}");
        assert!(
            matches!(methods[2], Method::Manual(hint) if !hint.is_empty()),
            "{id}"
        );
    }
}

#[test]
fn without_homebrew_each_server_plans_its_release_or_names_the_manual_route() {
    let tmp = tempfile::tempdir().unwrap();
    let env = Env {
        path: Vec::new(),
        user_dir: tmp.path().join("user"),
    };
    let platform = prebuilt::current_platform();
    for (id, release, _, _) in RELEASES {
        let planned = plan(recipe(id).unwrap(), &env);
        match platform.and_then(|p| release.asset(p)) {
            Some(asset) => {
                let planned = planned.unwrap();
                assert_eq!(planned.fetch.unwrap().asset, *asset, "{id}");
                assert!(planned.steps.is_empty(), "{id}");
                assert!(planned.expected.ends_with(release.binary), "{id}");
            }
            None => assert!(matches!(planned, Err(Blocked::Manual(_))), "{id}"),
        }
    }
}

/// Live smoke test: with no Homebrew (an empty `PATH`), installs each pinned release into a
/// temporary Dial directory through the real setup path (download, SHA-256 check, unpack,
/// health probe), then checks that both setup and the `lsp` tool's search directories find it.
/// Needs network access and downloads roughly 200 MB. Run with
/// `cargo test -p dial-tools --lib lsp_prebuilt::tests::live -- --ignored --nocapture`.
#[test]
#[ignore = "downloads every pinned language-server release for this platform"]
fn live_release_installs_pass_health_and_are_found_without_homebrew() {
    let tmp = tempfile::tempdir().unwrap();
    let env = Env {
        path: Vec::new(),
        user_dir: tmp.path().join("user"),
    };
    let platform = prebuilt::current_platform();
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let mut failures = Vec::new();
    for (id, release, _, _) in RELEASES {
        if platform.and_then(|p| release.asset(p)).is_none() {
            eprintln!("{id}: no pinned release for {platform:?}; manual route only");
            continue;
        }
        let target = recipe(id).unwrap();
        let installed = crate::setup::deps::run::install(id, &env, &cancel, &mut |line| {
            if line.starts_with("ok:") || line.contains("verified") {
                eprintln!("{id}: {line}");
            }
        });
        let location = match installed {
            Ok(location) => location,
            Err(error) => {
                failures.push(format!("{id}: install failed: {error:#}"));
                continue;
            }
        };
        if crate::setup::deps::locate(target, &env).as_ref() != Some(&location) {
            failures.push(format!(
                "{id}: setup does not locate {}",
                location.display()
            ));
        }
        let lsp_found = crate::tools::code::lsp::installed_dirs(&env.user_dir)
            .iter()
            .find_map(|dir| crate::platform::fs::executable_candidate(&dir.join(target.program)));
        if lsp_found.as_ref() != Some(&location) {
            failures.push(format!(
                "{id}: lsp search found {lsp_found:?}, expected {}",
                location.display()
            ));
        }
        eprintln!("{id}: installed and found at {}", location.display());
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
