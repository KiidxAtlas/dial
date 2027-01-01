use super::*;

#[test]
fn standalone_https_download_returns_handshake_error_without_app_startup() {
    let tmp = tempfile::tempdir().unwrap();
    let dest = tmp.path().join("archive");
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("https://{}/archive", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let mut stream = crate::tools::testkit::accept(&listener);
        let mut header = [0; 1];
        stream.read_exact(&mut header).unwrap();
        assert_eq!(header, [0x16], "expected a TLS handshake record");
    });
    let result = download_to(&url, &dest, 0, &AtomicBool::new(false), &mut |_| {});
    server.join().unwrap();
    assert!(result.is_err());
    assert!(!dest.exists());
}

#[test]
fn small_archive_progress_uses_response_size_only_when_known() {
    let tmp = tempfile::tempdir().unwrap();
    for (headers, body, known) in [
        ("Content-Length: 5", "hello", true),
        (
            "Transfer-Encoding: chunked",
            "5\r\nhello\r\n0\r\n\r\n",
            false,
        ),
    ] {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/archive", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            use std::io::{BufRead, BufReader};
            let mut stream = crate::tools::testkit::accept(&listener);
            for line in BufReader::new(&stream).lines() {
                if line.unwrap().is_empty() {
                    break;
                }
            }
            write!(
                stream,
                "HTTP/1.1 200 OK\r\n{headers}\r\nConnection: close\r\n\r\n{body}"
            )
            .unwrap();
        });
        let dest = tmp.path().join("archive");
        let mut lines = Vec::new();
        download_to(&url, &dest, 0, &AtomicBool::new(false), &mut |line| {
            lines.push(line.to_owned())
        })
        .unwrap();
        server.join().unwrap();
        assert_eq!(fs::read(dest).unwrap(), b"hello");
        assert!(
            lines.last().is_some_and(|line| line.contains("5 B")),
            "{lines:?}"
        );
        assert_eq!(lines.iter().any(|line| line.contains("100%")), known);
        assert_eq!(lines.iter().any(|line| line.contains('%')), known);
    }
}

#[test]
fn parses_bun_versions() {
    assert_eq!(parse_version("1.3.14"), Some((1, 3, 14)));
    assert_eq!(parse_version("bun 1.2.9\n"), Some((1, 2, 9)));
    assert_eq!(parse_version("nothing here"), None);
    assert!(parse_version("1.2.9").unwrap() < BUN_MIN);
}

#[test]
fn runtime_versions_accept_ga_releases_without_minor_parts() {
    for (text, want) in [
        ("openjdk 21 2023-09-19\nOpenJDK Runtime", Some((21, 0, 0))),
        ("openjdk 21.0.2 2024-01-16 LTS", Some((21, 0, 2))),
        ("Python 3.12.1", Some((3, 12, 1))),
        ("1.16.0", Some((1, 16, 0))),
        ("git version 2.43.0.windows.1", Some((2, 43, 0))),
        ("no version", None),
    ] {
        assert_eq!(runtime_version(text), want, "{text}");
    }
}

/// Launcher health checks never start the language server: jdtls answers --help, ElixirLS runs
/// the elixir_check script beside its (possibly symlinked) launcher.
#[cfg(unix)]
#[test]
fn launcher_health_uses_non_server_entry_points() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let script = |name: &str, body: &str| {
        let path = tmp.path().join(name);
        fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    };
    // A launcher that would block forever if started as a server.
    let jdtls = script(
        "jdtls",
        r#"[ "$1" = --help ] && echo "usage: jdtls [-h]" && exit 0; sleep 60"#,
    );
    assert!(health("jdtls", &jdtls, None).is_ok());
    let silent = script("jdtls-silent", "exit 0");
    assert!(health("jdtls", &silent, None).is_err());

    let launcher = script("language_server.sh", "sleep 60");
    let link = tmp.path().join("elixir-ls");
    std::os::unix::fs::symlink(&launcher, &link).unwrap();
    let missing = health("elixir-ls", &link, None).unwrap_err();
    assert!(missing.to_string().contains("elixir_check"), "{missing}");
    script("elixir_check.sh", "exit 0");
    assert!(health("elixir-ls", &link, None).is_ok());
    script("elixir_check.sh", "exit 1");
    assert!(health("elixir-ls", &link, None).is_err());
}

#[test]
fn cancelling_after_a_step_starts_terminates_its_descendant() {
    #[cfg(unix)]
    let (program, args) = ("sh", vec!["-c", "sleep 15 & echo $!; wait"]);
    #[cfg(windows)]
    let (program, args) = (
        "powershell.exe",
        vec![
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "$p = Start-Process powershell.exe -ArgumentList '-NoProfile -NonInteractive -Command Start-Sleep -Seconds 15' -PassThru; $p.Id; $p.WaitForExit()",
        ],
    );
    let step = Step {
        program: program.into(),
        args: args.into_iter().map(String::from).collect(),
        env: Vec::new(),
    };
    let cancel = AtomicBool::new(false);
    let mut descendant = None;
    let error = run_step(&step, &cancel, &mut |line| {
        if let Ok(pid) = line.parse::<i32>() {
            descendant = crate::platform::procinfo::ProcId::of(pid);
            cancel.store(true, Ordering::Release);
        }
    })
    .unwrap_err();
    assert!(error.to_string().contains("cancelled"), "{error}");
    let child = descendant.expect("observed running descendant");
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while child.alive() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!child.alive(), "step's descendant survived cancellation");
}

#[cfg(unix)]
#[test]
fn python_cli_health_uses_supported_help_and_propagates_failure() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let program = tmp.path().join("voice-cli");
    std::fs::write(
        &program,
        "#!/bin/sh\n[ \"$#\" = 1 ] && [ \"$1\" = --help ]\n",
    )
    .unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    let ids = ["piper", "mlx-whisper", "muse-inference"];
    for id in ids {
        health(id, &program, None).unwrap();
    }
    std::fs::write(&program, "#!/bin/sh\nexit 7\n").unwrap();
    for id in ids {
        assert!(
            health(id, &program, None).is_err(),
            "{id} must not hide a broken CLI"
        );
    }
}

#[test]
fn summary_counts_missing_capabilities_on_one_line_and_the_full_list_names_each() {
    let tmp = tempfile::tempdir().unwrap();
    let env = Env {
        path: Vec::new(),
        user_dir: tmp.path().join("dial"),
    };
    let full = list_text(&env, "dial doctor --fix");
    let missing = full.lines().filter(|line| line.starts_with("  · ")).count();
    assert!(missing > 0, "{full}");
    assert!(full.contains("dial doctor --fix bun"), "{full}");
    let summary = summary_text(&env, "dial doctor --all");
    assert!(
        summary.contains(&format!("Not set up: {missing} optional capabilit")),
        "{summary}"
    );
    assert!(
        summary.contains("`dial doctor --all` lists them"),
        "{summary}"
    );
    assert!(
        !summary.lines().any(|line| line.starts_with("  · ")),
        "{summary}"
    );
}

#[test]
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
#[ignore = "downloads the pinned MLX-Serve release (about 100 MB) into a temporary user folder"]
fn installs_the_pinned_mlx_serve_and_it_answers() {
    let user_dir = tempfile::tempdir().unwrap();
    let env = Env {
        path: Vec::new(),
        user_dir: user_dir.path().to_path_buf(),
    };
    let location = install("mlx-serve", &env, &AtomicBool::new(false), &mut |_| {}).unwrap();
    assert!(
        location.starts_with(user_dir.path()),
        "{}",
        location.display()
    );
    let version = probe(&location, &["--version"], &AtomicBool::new(false)).unwrap();
    assert!(version.contains("mlx-serve 26.11.3"), "{version}");
}

#[test]
fn cancelled_kokoro_setup_leaves_the_previous_selection_untouched() {
    use crate::config::settings_store::{self, Change, Scope};
    let tmp = tempfile::tempdir().unwrap();
    let project = tmp.path().join("project");
    fs::create_dir(&project).unwrap();
    let layout =
        crate::config::paths::Layout::with_user_dir(&project, tmp.path().join("home")).unwrap();
    settings_store::save_config(
        &layout,
        Scope::Project,
        &[Change::Set {
            path: "voice.tts.backend".into(),
            value: toml::Value::String("auto".into()),
        }],
    )
    .unwrap();
    let before = settings_store::load_layer(&layout, Scope::Project).unwrap();
    let error =
        install_and_save(&layout, "kokoro", &AtomicBool::new(true), &mut |_| {}).unwrap_err();
    assert!(format!("{error:#}").contains("cancelled"));
    assert_eq!(
        settings_store::load_layer(&layout, Scope::Project).unwrap(),
        before
    );
    assert!(
        settings_store::load_layer(&layout, Scope::Global)
            .unwrap()
            .get("voice")
            .is_none()
    );
    assert!(crate::voice::kokoro::installed(&layout.user_dir).is_none());
}

#[test]
#[ignore = "downloads the pinned Kokoro model and runtime (about 130 MB)"]
fn installs_probes_and_reselects_the_pinned_kokoro() {
    use crate::config::settings_store::{self, Scope};
    let tmp = tempfile::tempdir().unwrap();
    let project = tmp.path().join("project");
    fs::create_dir(&project).unwrap();
    let layout =
        crate::config::paths::Layout::with_user_dir(&project, tmp.path().join("home")).unwrap();
    let recipe = recipe("kokoro").unwrap();
    let env = Env {
        path: Vec::new(),
        user_dir: layout.user_dir.clone(),
    };
    let cancel = AtomicBool::new(false);
    assert!(!is_ready(recipe, &env));
    install_and_save(&layout, recipe.id, &cancel, &mut |_| {}).unwrap();
    assert!(is_ready(recipe, &env));
    let global = settings_store::load_layer(&layout, Scope::Global).unwrap();
    assert_eq!(global["voice"]["tts"]["backend"].as_str(), Some("kokoro"));
    let root = crate::voice::kokoro::installed(&layout.user_dir).unwrap();
    let wave = tmp.path().join("speech.wav");
    crate::voice::kokoro::synthesize(&root, "Speech is local.", 1.0, &wave, &cancel).unwrap();
    let data = fs::read(&wave).unwrap();
    assert_eq!(&data[..4], b"RIFF");
    assert_eq!(u32::from_le_bytes(data[24..28].try_into().unwrap()), 24_000);
    assert!(data[44..].iter().any(|&byte| byte != 0));
    install_and_save(&layout, recipe.id, &cancel, &mut |line| {
        panic!("unexpected reinstall: {line}")
    })
    .unwrap();
}

/// Real downloads, a private install directory, and native binaries. CI runs this on
/// each desktop OS; the ordinary offline unit suite must not depend on the network.
#[test]
#[ignore = "downloads the native eSpeak and Whisper runtimes and the English Whisper model"]
fn native_voice_setup_round_trip_without_homebrew() {
    use crate::voice::{VoiceEnv, process as voice_process, tts};
    let tmp = tempfile::tempdir().unwrap();
    // cmake itself is commonly next to brew on macOS. Preserve just the build
    // tools from that prefix rather than making Homebrew a hidden prerequisite.
    #[cfg(unix)]
    let fixture_bin = tmp.path().join("toolchain");
    let mut env = Env::current(&tmp.path().join("Dial home"));
    #[cfg(unix)]
    {
        fs::create_dir(&fixture_bin).unwrap();
        for name in ["cmake", "make", "cc", "c++", "ninja", "pkg-config"] {
            if let Some(tool) = env.find(name) {
                std::os::unix::fs::symlink(tool, fixture_bin.join(name)).unwrap();
            }
        }
    }
    // Source-build fallbacks may need a compiler. Keep the normal toolchain
    // available but do not let a preinstalled voice tool or Brew mask the route.
    env.path.retain(|dir| {
        ["brew", "whisper-cli", "espeak-ng"]
            .iter()
            .all(|name| crate::platform::fs::executable_candidate(&dir.join(name)).is_none())
    });
    #[cfg(unix)]
    env.path.insert(0, fixture_bin);
    let cancel = AtomicBool::new(false);
    let espeak = install("espeak-ng", &env, &cancel, &mut |line| eprintln!("{line}")).unwrap();
    let wave = tmp.path().join("test speech.wav");
    let spec = tts::command(
        &tts::TtsBackend::Espeak(espeak),
        &VoiceEnv::default(),
        &wave,
    )
    .unwrap();
    voice_process::run(
        &spec,
        Some(b"This is a speech test."),
        &cancel,
        PROBE_TIMEOUT,
    )
    .unwrap();
    let wav = fs::read(wave).unwrap();
    assert!(wav.starts_with(b"RIFF") && wav[44..].iter().any(|&b| b != 0));
    // install() also loads the model and runs a transcription probe before success.
    let whisper = install("whisper-cpp", &env, &cancel, &mut |line| {
        eprintln!("{line}")
    })
    .unwrap();
    assert_eq!(locate(recipe("whisper-cpp").unwrap(), &env), Some(whisper));
    assert!(is_ready(recipe("whisper-cpp").unwrap(), &env));
}

#[cfg(unix)]
#[test]
fn a_chosen_executable_is_checked_saved_and_forgotten() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let script = |name: &str, body: &str| {
        let path = tmp.path().join(name);
        fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    };
    let env = Env {
        path: Vec::new(),
        user_dir: tmp.path().join("user"),
    };
    let target = recipe("vllm").unwrap();
    let good = script("my vllm", "echo usage");
    let broken = script("broken", "exit 3");
    let saved = || crate::llm::local_format::chosen_server("vllm", &env.user_dir);

    assert!(choose_executable(&env, "vllm", Some(&broken)).is_err());
    assert!(choose_executable(&env, "vllm", Some(&tmp.path().join("missing"))).is_err());
    assert!(choose_executable(&env, "gopls", Some(&good)).is_err());
    assert_eq!(saved(), None, "a rejected program must not be saved");

    choose_executable(&env, "vllm", Some(&good)).unwrap();
    assert_eq!(saved().as_ref(), Some(&good));
    // Ready even where Dial could never install it.
    assert_eq!(locate(target, &env).as_ref(), Some(&good));

    // A choice that stops working is reported, not replaced by another install.
    fs::remove_file(&good).unwrap();
    assert_eq!(locate(target, &env), None);
    let blocker = super::super::plan::setup_blocker(target, &env).unwrap();
    assert!(blocker.contains("my vllm"), "{blocker}");

    choose_executable(&env, "vllm", None).unwrap();
    assert_eq!(saved(), None);
}

#[cfg(unix)]
#[test]
fn ffmpeg_is_checked_with_its_own_version_flag_and_with_its_ffprobe() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = super::super::install_dir(tmp.path(), "ffmpeg");
    std::fs::create_dir_all(&dir).unwrap();
    let write = |name: &str, body: &str| {
        let path = dir.join(name);
        std::fs::write(&path, body).unwrap();
        crate::platform::fs::set_mode(&path, 0o755).unwrap();
        path
    };
    let answers = "#!/bin/sh\n[ \"$1\" = -version ] || exit 8\necho \"ffmpeg version 7\"\n";
    let ffmpeg = write("ffmpeg", answers);
    assert_eq!(health("ffmpeg", &ffmpeg, None).unwrap(), "ffmpeg version 7");
    let ffprobe = write("ffprobe", answers);
    assert!(health("ffmpeg", &ffmpeg, None).is_ok());
    let managed = |name| super::super::managed_media_program(name, tmp.path());
    assert_eq!(managed("ffmpeg"), Some(ffmpeg.clone()));
    assert_eq!(managed("ffprobe"), Some(ffprobe));
    assert_eq!(managed("sox"), None);
    write("ffprobe", "#!/bin/sh\nexit 1\n");
    assert!(health("ffmpeg", &ffmpeg, None).is_err());
}

#[test]
#[ignore = "downloads the pinned FFmpeg and ffprobe builds (about 50 MB) into a temporary user folder"]
fn installs_the_pinned_ffmpeg_and_ffprobe_and_they_answer() {
    let tmp = tempfile::tempdir().unwrap();
    let env = Env {
        path: Vec::new(),
        user_dir: tmp.path().to_path_buf(),
    };
    install("ffmpeg", &env, &AtomicBool::new(false), &mut |_| {}).unwrap();
    assert!(super::super::managed_media_program("ffprobe", tmp.path()).is_some());
}
