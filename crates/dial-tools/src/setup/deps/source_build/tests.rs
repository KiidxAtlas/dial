use super::*;
use crate::setup::deps::plan::tests::fake_tools;
use crate::setup::deps::recipe;

const DEP_SOURCE: CmakeSource = CmakeSource {
    deps: &[(
        "sonic-git",
        Archive {
            url: "https://example.invalid/sonic.tar.gz",
            sha256: "00",
        },
    )],
    ..WHISPER_CPP
};

fn source_plan(env: &Env, uv: Option<PathBuf>) -> Result<Plan, Blocked> {
    let whisper = recipe("whisper-cpp").unwrap();
    let dest = env.user_dir.join("tools/whisper-cpp");
    plan(whisper, &DEP_SOURCE, env, &dest, uv)
}

fn toolchain_present() -> bool {
    !cfg!(target_os = "macos") || apple_developer_tools()
}

#[test]
fn glibc_versions_parse_and_compare() {
    for (text, expected) in [
        ("2.34", Some((2, 34))),
        ("2.28\n", Some((2, 28))),
        ("2.39.9000", Some((2, 39))),
        ("2", None),
        ("musl", None),
    ] {
        assert_eq!(parse_glibc(text), expected, "{text}");
    }
}

#[test]
fn whisper_builds_only_where_no_prebuilt_ships() {
    for platform in WHISPER_CPP.platforms {
        let prebuilt = super::super::prebuilt::WHISPER_CPP.asset(platform);
        assert!(prebuilt.is_none(), "{platform}");
    }
}

#[test]
fn source_plan_uses_cmake_on_path_and_stages_beside_the_install() {
    if !toolchain_present() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let env = fake_tools(tmp.path(), &["cmake", "cc", "c++", "make", "uv"]);
    let uv = env.find("uv");
    let planned = source_plan(&env, uv).unwrap();
    assert!(is_source_plan(&planned));
    let dest = env.user_dir.join("tools/whisper-cpp");
    let work = work_dir(&dest);
    assert_eq!(work, env.user_dir.join("tools/whisper-cpp.build"));
    assert_eq!(planned.expected, dest.join("bin/whisper-cli"));
    let fetch = planned.fetch.as_ref().unwrap();
    assert_eq!(fetch.asset.url, WHISPER_CPP.source.url);
    assert_eq!(fetch.dest, work.join("src"));
    assert_eq!(fetch.also[0].dest, work.join("deps/sonic-git"));
    let cmake = env.find("cmake").unwrap().display().to_string();
    assert_eq!(planned.steps.len(), 3);
    for step in &planned.steps {
        assert_eq!(step.program, cmake, "an installed CMake is used directly");
        assert!(!step.args.iter().any(|arg| arg == "tool"));
    }
    let configure = &planned.steps[0].args;
    for expected in [
        format!("-DCMAKE_INSTALL_PREFIX={}", dest.display()),
        format!(
            "-DFETCHCONTENT_SOURCE_DIR_SONIC-GIT={}",
            work.join("deps/sonic-git").display()
        ),
        format!(
            "-DCMAKE_CXX_COMPILER={}",
            env.find("c++").unwrap().display()
        ),
        "-DBUILD_SHARED_LIBS=OFF".to_owned(),
        "-DGGML_OPENMP=OFF".to_owned(),
    ] {
        assert!(configure.contains(&expected), "{expected}: {configure:?}");
    }
    let install = &planned.steps[2].args;
    assert_eq!(install[0], "--install");
    assert!(install.ends_with(&["--prefix".into(), work.join("prefix").display().to_string()]));
}

#[test]
fn source_plan_runs_pinned_cmake_through_an_installed_uv_or_names_missing_tools() {
    if !toolchain_present() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let env = fake_tools(tmp.path(), &["cc", "c++", "make", "uv"]);
    let planned = source_plan(&env, env.find("uv")).unwrap();
    assert_eq!(
        planned.steps[0].args[..6],
        [
            "tool",
            "run",
            "--no-config",
            "--from",
            CMAKE_REQUIREMENT,
            "cmake"
        ]
    );
    let bare = fake_tools(tmp.path().join("bare").as_path(), &["cc"]);
    let Err(Blocked::Manual(hint)) = source_plan(&bare, None) else {
        panic!("a missing toolchain must block");
    };
    for tool in ["cmake", "C++ compiler", "make"] {
        assert!(hint.contains(tool), "{hint}");
    }
    assert!(!hint.contains("C compiler (cc)"), "{hint}");
}

fn manual_plan(dest: &Path, steps: Vec<Step>) -> Plan {
    Plan {
        id: "whisper-cpp",
        method: format!("{METHOD_PREFIX}: test"),
        destination: dest.to_path_buf(),
        fetch: None,
        steps,
        expected: dest.join("bin/whisper-cli"),
    }
}

#[test]
fn failed_builds_keep_the_previous_install_and_remove_scratch() {
    let tmp = tempfile::tempdir().unwrap();
    let dest = tmp.path().join("whisper-cpp");
    fs::create_dir_all(dest.join("bin")).unwrap();
    fs::write(dest.join("bin/whisper-cli"), b"old").unwrap();
    let work = work_dir(&dest);
    fs::create_dir_all(work.join("build")).unwrap();
    let failing = Step {
        program: tmp.path().join("missing-cmake").display().to_string(),
        args: Vec::new(),
        env: Vec::new(),
    };
    assert!(
        run(
            &manual_plan(&dest, vec![failing]),
            &AtomicBool::new(false),
            &mut |_| {}
        )
        .is_err()
    );
    assert_eq!(fs::read(dest.join("bin/whisper-cli")).unwrap(), b"old");
    assert!(!work.exists());
    // A build that installs nothing is refused before the swap.
    assert!(
        run(
            &manual_plan(&dest, Vec::new()),
            &AtomicBool::new(false),
            &mut |_| {}
        )
        .is_err()
    );
    assert_eq!(fs::read(dest.join("bin/whisper-cli")).unwrap(), b"old");
}

#[cfg(unix)]
#[test]
fn scratch_symlinks_are_refused_and_successful_builds_replace_the_install() {
    let tmp = tempfile::tempdir().unwrap();
    let dest = tmp.path().join("whisper-cpp");
    let work = work_dir(&dest);
    let outside = tmp.path().join("outside");
    fs::create_dir_all(&outside).unwrap();
    std::os::unix::fs::symlink(&outside, &work).unwrap();
    assert!(
        run(
            &manual_plan(&dest, Vec::new()),
            &AtomicBool::new(false),
            &mut |_| {}
        )
        .is_err()
    );
    assert!(outside.exists());
    fs::remove_file(&work).unwrap();

    fs::create_dir_all(&dest).unwrap();
    fs::write(dest.join("stale"), b"old").unwrap();
    let staged = work.join("prefix/bin/whisper-cli");
    let build = Step {
        program: "/bin/sh".into(),
        args: vec![
            "-c".into(),
            format!(
                "mkdir -p '{0}' && printf '#!/bin/sh\\n' > '{1}' && chmod +x '{1}'",
                staged.parent().unwrap().display(),
                staged.display()
            ),
        ],
        env: Vec::new(),
    };
    run(
        &manual_plan(&dest, vec![build]),
        &AtomicBool::new(false),
        &mut |_| {},
    )
    .unwrap();
    assert!(dest.join("bin/whisper-cli").is_file());
    assert!(!dest.join("stale").exists());
    assert!(!work.exists());
}

#[test]
fn swap_restores_the_previous_install_when_the_move_fails() {
    let tmp = tempfile::tempdir().unwrap();
    let dest = tmp.path().join("tool");
    fs::create_dir_all(&dest).unwrap();
    fs::write(dest.join("keep"), b"old").unwrap();
    let previous = tmp.path().join("previous");
    assert!(swap(&tmp.path().join("never-staged"), &dest, &previous).is_err());
    assert_eq!(fs::read(dest.join("keep")).unwrap(), b"old");
    assert!(!previous.exists());
}
