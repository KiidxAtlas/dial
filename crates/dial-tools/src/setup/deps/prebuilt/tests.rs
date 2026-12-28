use super::*;
use std::io::Write;

#[test]
fn every_pinned_asset_has_a_full_digest_and_a_known_platform() {
    for prebuilt in [NODE, BUN, UV] {
        for asset in prebuilt.assets {
            assert_eq!(asset.sha256.len(), 64, "{}", asset.url);
            assert!(asset.sha256.chars().all(|c| c.is_ascii_hexdigit()));
            assert!(asset.url.starts_with("https://"));
            assert!(matches!(
                asset.platform,
                "darwin-arm64"
                    | "darwin-x64"
                    | "linux-x64"
                    | "linux-arm64"
                    | "linux-x64-musl"
                    | "linux-arm64-musl"
                    | "win32-x64"
                    | "win32-arm64"
            ));
        }
        assert!(prebuilt.asset("darwin-arm64").is_some());
        assert!(prebuilt.asset("plan9-mips").is_none());
    }
}

#[test]
fn release_platforms_distinguish_linux_libcs_and_reject_unknown_targets() {
    for (os, arch, abi, expected) in [
        ("linux", "x86_64", "gnu", Some("linux-x64")),
        ("linux", "aarch64", "gnu", Some("linux-arm64")),
        ("linux", "x86_64", "musl", Some("linux-x64-musl")),
        ("linux", "aarch64", "musl", Some("linux-arm64-musl")),
        ("linux", "x86_64", "uclibc", None),
        ("linux", "riscv64", "musl", None),
        ("macos", "aarch64", "", Some("darwin-arm64")),
        ("macos", "x86_64", "", Some("darwin-x64")),
        ("windows", "aarch64", "msvc", Some("win32-arm64")),
        ("windows", "x86_64", "msvc", Some("win32-x64")),
        ("freebsd", "x86_64", "", None),
    ] {
        assert_eq!(platform_key(os, arch, abi), expected, "{os} {arch} {abi}");
    }
}

#[test]
fn musl_runtimes_use_native_archives_and_do_not_offer_glibc_model_servers() {
    for platform in ["linux-x64-musl", "linux-arm64-musl"] {
        for (runtime, format) in [
            (NODE, Format::TarGz),
            (BUN, Format::Zip),
            (UV, Format::TarGz),
        ] {
            let asset = runtime.asset(platform).unwrap();
            assert!(asset.url.contains("-musl"), "{}", asset.url);
            assert_eq!(asset.format, format);
        }
        for runtime in [LLAMA_CPP, SD_CPP] {
            assert!(runtime.asset(platform).is_none());
        }
    }
}

#[test]
fn windows_setup_runtimes_have_pinned_native_archives_for_each_architecture() {
    for arch in ["win32-x64", "win32-arm64"] {
        let asset = BUN.asset(arch).expect("missing Windows Bun archive");
        assert_eq!(asset.format, Format::Zip);
        assert!(asset.url.contains("/bun-windows-"));
        assert_eq!(NODE.asset(arch).unwrap().format, Format::Zip);
        assert_eq!(UV.asset(arch).unwrap().format, Format::FlatZip);
    }
}

#[test]
fn top_folder_is_removed_and_traversal_is_refused() {
    assert_eq!(inside_top(Path::new("node-v1/"), true).unwrap(), None);
    assert_eq!(
        inside_top(Path::new("node-v1/bin/node"), true).unwrap(),
        Some(PathBuf::from("bin/node"))
    );
    assert!(inside_top(Path::new("node-v1/../etc/passwd"), true).is_err());
    assert!(inside_top(Path::new("/etc/passwd"), true).is_err());
    assert!(inside_top(Path::new("top/../x"), true).is_err());
}

#[test]
fn flat_archives_keep_every_member_at_its_path() {
    assert_eq!(
        inside_top(Path::new("llama-server.exe"), false).unwrap(),
        Some(PathBuf::from("llama-server.exe"))
    );
    assert_eq!(
        inside_top(Path::new("llama-b1/llama-server"), true).unwrap(),
        Some(PathBuf::from("llama-server"))
    );
}

#[test]
fn llama_cpp_pins_each_platform_archive_with_its_layout() {
    assert_eq!(
        LLAMA_CPP.asset("win32-x64").unwrap().format,
        Format::FlatZip
    );
    assert_eq!(LLAMA_CPP.asset("linux-x64").unwrap().format, Format::TarGz);
    for asset in LLAMA_CPP.assets {
        assert_eq!(asset.sha256.len(), 64, "{}", asset.url);
        assert!(
            asset
                .url
                .starts_with("https://github.com/ggml-org/llama.cpp/")
        );
    }
}

#[test]
fn sd_cpp_pins_a_flat_archive_for_each_supported_platform() {
    for platform in ["darwin-arm64", "linux-x64", "win32-x64"] {
        let asset = SD_CPP.asset(platform).unwrap();
        assert_eq!(asset.format, Format::FlatZip, "{platform}");
        assert_eq!(asset.sha256.len(), 64, "{}", asset.url);
        assert!(asset.url.starts_with(
            "https://github.com/leejet/stable-diffusion.cpp/releases/download/master-1106-532d2c1/"
        ));
    }
}

#[test]
fn mlx_serve_pins_its_apple_silicon_archive_only() {
    let asset = MLX_SERVE.asset("darwin-arm64").unwrap();
    assert_eq!(asset.format, Format::TarGz);
    assert_eq!(asset.sha256.len(), 64);
    assert!(
        asset
            .url
            .starts_with("https://github.com/ddalcu/mlx-serve/releases/download/v26.11.3/")
    );
    for platform in ["darwin-x64", "linux-x64", "linux-arm64", "win32-x64"] {
        assert!(MLX_SERVE.asset(platform).is_none(), "{platform}");
    }
}

#[test]
fn symlinks_must_stay_inside_the_install_directory() {
    assert!(link_stays_inside(
        Path::new("bin/npm"),
        Path::new("../lib/npm-cli.js")
    ));
    assert!(!link_stays_inside(
        Path::new("bin/npm"),
        Path::new("../../etc/passwd")
    ));
    assert!(!link_stays_inside(
        Path::new("bin/npm"),
        Path::new("/usr/bin/env")
    ));
    assert!(!link_stays_inside(Path::new("a"), Path::new("../x")));
}

fn tgz(dir: &Path, entries: &[(&str, &[u8])]) -> PathBuf {
    let path = dir.join("runtime.tar.gz");
    let encoder =
        flate2::write::GzEncoder::new(File::create(&path).unwrap(), flate2::Compression::fast());
    let mut builder = tar::Builder::new(encoder);
    for (name, body) in entries {
        let mut header = tar::Header::new_gnu();
        header.set_size(body.len() as u64);
        header.set_mode(0o755);
        header.set_cksum();
        builder.append_data(&mut header, name, *body).unwrap();
    }
    builder.into_inner().unwrap().finish().unwrap();
    path
}

#[test]
fn tar_extraction_strips_the_top_folder_and_keeps_modes() {
    let tmp = tempfile::tempdir().unwrap();
    let archive = tgz(tmp.path(), &[("top/bin/tool", b"#!/bin/sh\n")]);
    let dest = tmp.path().join("out");
    fs::create_dir_all(&dest).unwrap();
    extract_tar_gz(&archive, &dest).unwrap();
    assert!(dest.join("bin/tool").is_file());
}

#[test]
fn zip_extraction_strips_the_top_folder() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("runtime.zip");
    let mut writer = zip::ZipWriter::new(File::create(&path).unwrap());
    let options = zip::write::SimpleFileOptions::default().unix_permissions(0o755);
    writer.start_file("bun-test/bun", options).unwrap();
    writer.write_all(b"#!/bin/sh\n").unwrap();
    writer.finish().unwrap();
    let dest = tmp.path().join("out");
    fs::create_dir_all(&dest).unwrap();
    extract_zip(&path, &dest, true).unwrap();
    assert!(dest.join("bun").is_file());
}

#[test]
fn flat_zip_extraction_keeps_files_at_the_root() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("runtime.zip");
    let mut writer = zip::ZipWriter::new(File::create(&path).unwrap());
    let options = zip::write::SimpleFileOptions::default().unix_permissions(0o755);
    writer.start_file("llama-server.exe", options).unwrap();
    writer.write_all(b"MZ").unwrap();
    writer.finish().unwrap();
    let dest = tmp.path().join("out");
    fs::create_dir_all(&dest).unwrap();
    extract_zip(&path, &dest, false).unwrap();
    assert!(dest.join("llama-server.exe").is_file());
}

#[test]
fn flat_and_single_file_downloads_unpack_at_the_install_root() {
    let tmp = tempfile::tempdir().unwrap();
    let tar = {
        let mut builder = tar::Builder::new(Vec::new());
        let mut header = tar::Header::new_gnu();
        header.set_size(10);
        header.set_mode(0o755);
        header.set_cksum();
        builder
            .append_data(&mut header, "tool", &b"#!/bin/sh\n"[..])
            .unwrap();
        builder.into_inner().unwrap()
    };
    let xz = tmp.path().join("tool.tar.xz");
    let mut writer =
        lzma_rust2::XzWriter::new(Vec::new(), lzma_rust2::XzOptions::with_preset(0)).unwrap();
    writer.write_all(&tar).unwrap();
    let packed = writer.finish().unwrap();
    fs::write(&xz, &packed[..packed.len() - 1]).unwrap();
    let invalid = tmp.path().join("invalid");
    fs::create_dir(&invalid).unwrap();
    assert!(unpack(&xz, Format::FlatTarXz, &invalid).is_err());
    assert!(!invalid.join("tool").exists());
    fs::write(&xz, packed).unwrap();
    let binary = tmp.path().join("tool-linux-x64");
    fs::write(&binary, b"#!/bin/sh\n").unwrap();
    for (index, (archive, format)) in [
        (
            tgz(tmp.path(), &[("tool", b"#!/bin/sh\n")]),
            Format::FlatTarGz,
        ),
        (xz, Format::FlatTarXz),
        (binary, Format::Binary("tool")),
    ]
    .into_iter()
    .enumerate()
    {
        let dest = tmp.path().join(format!("out-{index}"));
        fs::create_dir_all(&dest).unwrap();
        unpack(&archive, format, &dest).unwrap();
        assert!(
            crate::platform::fs::is_executable(&dest.join("tool")) || cfg!(windows),
            "{format:?}"
        );
        assert_eq!(fs::read(dest.join("tool")).unwrap(), b"#!/bin/sh\n");
    }
}

#[test]
fn single_file_download_names_must_be_plain() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("download");
    fs::write(&file, b"x").unwrap();
    for name in ["../escape", "bin/tool", "/abs", ""] {
        assert!(
            unpack(&file, Format::Binary(name), tmp.path()).is_err(),
            "{name}"
        );
    }
}

/// Builds a `.tar.gz` holding files and symlinks under `top/`, like whisper.cpp's Linux release.
fn tgz_with_links(dir: &Path, top: &str, files: &[&str], links: &[(&str, &str)]) -> PathBuf {
    let path = dir.join(format!("{top}.tar.gz"));
    let encoder =
        flate2::write::GzEncoder::new(File::create(&path).unwrap(), flate2::Compression::fast());
    let mut builder = tar::Builder::new(encoder);
    for (link, target) in links {
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(tar::EntryType::Symlink);
        header.set_size(0);
        builder
            .append_link(&mut header, format!("{top}/{link}"), target)
            .unwrap();
    }
    for name in files {
        let mut header = tar::Header::new_gnu();
        header.set_size(2);
        header.set_mode(0o755);
        header.set_cksum();
        builder
            .append_data(&mut header, format!("{top}/{name}"), &b"ok"[..])
            .unwrap();
    }
    builder.into_inner().unwrap().finish().unwrap();
    path
}

#[test]
fn whisper_pins_every_release_platform_it_ships() {
    for (platform, format, name) in [
        ("linux-x64", Format::TarGz, "whisper-bin-ubuntu-x64.tar.gz"),
        (
            "linux-arm64",
            Format::TarGz,
            "whisper-bin-ubuntu-arm64.tar.gz",
        ),
        ("win32-x64", Format::Zip, "whisper-bin-x64.zip"),
        ("win32-arm64", Format::Zip, "whisper-bin-win-cpu-arm64.zip"),
    ] {
        let asset = WHISPER_CPP.asset(platform).unwrap();
        assert_eq!(asset.format, format, "{platform}");
        assert_eq!(
            asset.url,
            format!("https://github.com/ggml-org/whisper.cpp/releases/download/b5454/{name}")
        );
        assert!(valid_test_digest(asset.sha256), "{platform}");
    }
    for platform in [
        "darwin-arm64",
        "darwin-x64",
        "linux-x64-musl",
        "linux-arm64-musl",
    ] {
        assert!(WHISPER_CPP.asset(platform).is_none(), "{platform}");
    }
}

fn valid_test_digest(digest: &str) -> bool {
    digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Member names and links copied from the b5454 archives: Linux keeps `.so` symlinks beside
/// `whisper-cli` under one folder; Windows keeps the DLLs beside it under `Release/`.
#[test]
fn whisper_release_layouts_put_the_cli_where_setup_expects_it() {
    let tmp = tempfile::tempdir().unwrap();
    let linux = tgz_with_links(
        tmp.path(),
        "whisper-bin-ubuntu-arm64",
        &[
            "whisper-cli",
            "libwhisper.so.1.9.5",
            "libggml.so.1.0.0",
            "libggml-cpu.so",
        ],
        &[
            ("libwhisper.so.1", "libwhisper.so.1.9.5"),
            ("libggml.so.1", "libggml.so.1.0.0"),
        ],
    );
    let windows = tmp.path().join("whisper-bin-win-cpu-arm64.zip");
    let mut writer = zip::ZipWriter::new(File::create(&windows).unwrap());
    for name in [
        "whisper-cli.exe",
        "whisper.dll",
        "ggml.dll",
        "libomp140.aarch64.dll",
    ] {
        writer
            .start_file(
                format!("Release/{name}"),
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
        writer.write_all(b"MZ").unwrap();
    }
    writer.finish().unwrap();
    let out = tmp.path().join("windows");
    fs::create_dir_all(&out).unwrap();
    unpack(&windows, Format::Zip, &out).unwrap();
    for name in ["whisper-cli.exe", "whisper.dll", "libomp140.aarch64.dll"] {
        assert!(out.join(name).is_file(), "{name}");
    }
    if cfg!(unix) {
        let out = tmp.path().join("linux");
        fs::create_dir_all(&out).unwrap();
        unpack(&linux, Format::TarGz, &out).unwrap();
        assert!(crate::platform::fs::is_executable(&out.join("whisper-cli")));
        assert_eq!(fs::read(out.join("libwhisper.so.1")).unwrap(), b"ok");
        assert_eq!(fs::read(out.join("libggml.so.1")).unwrap(), b"ok");
        assert_eq!(WHISPER_CPP.binary, "whisper-cli");
    }
}

/// Checks downloaded release archives against their pins and layout. Run with
/// `DIAL_WHISPER_ARCHIVES=<dir holding the four b5454 assets> cargo test -- --ignored`.
#[test]
#[ignore = "needs the real whisper.cpp release archives"]
fn real_whisper_archives_match_their_pins_and_unpack() {
    let dir =
        PathBuf::from(std::env::var_os("DIAL_WHISPER_ARCHIVES").expect("DIAL_WHISPER_ARCHIVES"));
    for asset in WHISPER_CPP.assets {
        let archive = dir.join(asset.url.rsplit('/').next().unwrap());
        assert_eq!(
            sha256_file(&archive).unwrap(),
            asset.sha256,
            "{}",
            asset.url
        );
        if cfg!(windows) && asset.format == Format::TarGz {
            continue;
        }
        let out = tempfile::tempdir().unwrap();
        unpack(&archive, asset.format, out.path()).unwrap();
        let cli = if asset.format == Format::Zip {
            "whisper-cli.exe"
        } else {
            "whisper-cli"
        };
        assert!(out.path().join(cli).is_file(), "{}", asset.url);
        if asset.format == Format::TarGz {
            assert!(
                out.path().join("libwhisper.so.1").is_file(),
                "{}",
                asset.url
            );
        }
    }
}

#[test]
fn ollama_pins_only_archives_dial_can_unpack() {
    for (platform, format) in [
        ("darwin-arm64", Format::FlatTarGz),
        ("darwin-x64", Format::FlatTarGz),
        ("win32-arm64", Format::FlatZip),
        ("win32-x64", Format::FlatZip),
        ("linux-x64", Format::FlatTarZst),
        ("linux-arm64", Format::FlatTarZst),
    ] {
        let asset = OLLAMA.asset(platform).unwrap();
        assert_eq!(asset.format, format, "{platform}");
        assert!(valid_pin(asset), "{}", asset.url);
    }
    for platform in ["linux-x64-musl", "linux-arm64-musl"] {
        assert!(OLLAMA.asset(platform).is_none(), "{platform}");
    }
}

fn valid_pin(asset: &Asset) -> bool {
    asset.sha256.len() == 64
        && asset
            .url
            .starts_with("https://github.com/ollama/ollama/releases/download/v0.40.26/")
}

#[test]
fn ffmpeg_and_ffprobe_come_from_the_same_release_for_every_platform() {
    // One Windows Arm64 archive holds both programs, so it has no separate ffprobe download.
    let both = FFMPEG.asset("win32-arm64").unwrap();
    assert_eq!(
        both.format,
        Format::ZipPrograms(&["ffmpeg.exe", "ffprobe.exe"])
    );
    assert_eq!(both.sha256.len(), 64);
    assert!(FFPROBE.asset("win32-arm64").is_none());
    let paired = || FFMPEG.assets.iter().filter(|a| a.platform != both.platform);
    for (ffmpeg, ffprobe) in paired().zip(FFPROBE.assets) {
        assert_eq!(ffmpeg.platform, ffprobe.platform);
        assert_eq!(
            ffmpeg
                .url
                .replace("/ffmpeg-darwin", "/ffprobe-darwin")
                .replace("/ffmpeg-linux", "/ffprobe-linux")
                .replace("/ffmpeg-win32", "/ffprobe-win32"),
            ffprobe.url
        );
        assert_ne!(ffmpeg.sha256, ffprobe.sha256);
        for asset in [ffmpeg, ffprobe] {
            assert_eq!(asset.sha256.len(), 64, "{}", asset.url);
        }
    }
    assert_eq!(paired().count(), FFPROBE.assets.len());
}

#[test]
fn a_gzipped_program_unpacks_as_an_executable_and_a_cut_download_fails() {
    let tmp = tempfile::tempdir().unwrap();
    let mut writer = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    writer.write_all(b"#!/bin/sh\n").unwrap();
    let packed = writer.finish().unwrap();
    let archive = tmp.path().join("tool.gz");
    fs::write(&archive, &packed).unwrap();
    unpack(&archive, Format::Gz("tool"), tmp.path()).unwrap();
    let tool = tmp.path().join("tool");
    assert_eq!(fs::read(&tool).unwrap(), b"#!/bin/sh\n");
    assert!(crate::platform::fs::is_executable(&tool) || cfg!(windows));
    fs::write(&archive, &packed[..packed.len() - 4]).unwrap();
    assert!(unpack(&archive, Format::Gz("tool"), tmp.path()).is_err());
    assert!(unpack(&archive, Format::Gz("../tool"), tmp.path()).is_err());
}

#[test]
fn a_zstd_archive_keeps_its_bin_and_lib_folders() {
    let tmp = tempfile::tempdir().unwrap();
    let mut builder = tar::Builder::new(Vec::new());
    for (name, body) in [("bin/ollama", "#!/bin/sh\n"), ("lib/ollama/lib.so", "lib")] {
        let mut header = tar::Header::new_gnu();
        header.set_size(body.len() as u64);
        header.set_mode(0o755);
        header.set_cksum();
        builder
            .append_data(&mut header, name, body.as_bytes())
            .unwrap();
    }
    let tar = builder.into_inner().unwrap();
    let mut packed = Vec::new();
    ruzstd::encoding::compress(
        tar.as_slice(),
        &mut packed,
        ruzstd::encoding::CompressionLevel::Fastest,
    );
    let archive = tmp.path().join("ollama.tar.zst");
    fs::write(&archive, &packed).unwrap();
    let out = tmp.path().join("out");
    fs::create_dir(&out).unwrap();
    unpack(&archive, Format::FlatTarZst, &out).unwrap();
    assert!(crate::platform::fs::is_executable(&out.join("bin/ollama")) || cfg!(windows));
    assert_eq!(fs::read(out.join("lib/ollama/lib.so")).unwrap(), b"lib");

    for bad in [&packed[..packed.len() / 2], b"not zstd".as_slice()] {
        fs::write(&archive, bad).unwrap();
        let out = tempfile::tempdir().unwrap();
        assert!(unpack(&archive, Format::FlatTarZst, out.path()).is_err());
    }
}

#[test]
fn a_programs_zip_installs_only_the_named_programs_at_the_root() {
    let tmp = tempfile::tempdir().unwrap();
    let archive = tmp.path().join("ffmpeg.zip");
    let mut writer = zip::ZipWriter::new(File::create(&archive).unwrap());
    for name in [
        "LICENSE.txt",
        "bin/ffmpeg.exe",
        "bin/ffplay.exe",
        "bin/ffprobe.exe",
    ] {
        writer
            .start_file(
                format!("ffmpeg-n8/{name}"),
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
        writer.write_all(name.as_bytes()).unwrap();
    }
    writer.finish().unwrap();
    let out = tmp.path().join("out");
    fs::create_dir(&out).unwrap();
    let programs = Format::ZipPrograms(&["ffmpeg.exe", "ffprobe.exe"]);
    unpack(&archive, programs, &out).unwrap();
    let mut names: Vec<_> = fs::read_dir(&out)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    assert_eq!(names, ["ffmpeg.exe", "ffprobe.exe"]);
    assert_eq!(
        fs::read(out.join("ffprobe.exe")).unwrap(),
        b"bin/ffprobe.exe"
    );
    let error = unpack(&archive, Format::ZipPrograms(&["other.exe"]), &out).unwrap_err();
    assert!(error.to_string().contains("other.exe"), "{error}");
}
