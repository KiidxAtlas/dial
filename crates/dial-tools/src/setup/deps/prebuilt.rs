//! Verified direct downloads of prebuilt runtimes, the fallback when no package manager is present.
//!
//! Each archive is a release asset pinned by version and SHA-256 per platform: the project's own,
//! except FFmpeg, which publishes source only (see [`FFMPEG`]).
//! The download is refused unless its digest matches, then extracted into a staging directory
//! inside Dial's install directory. Extraction rejects absolute paths, `..`, hard links and
//! symlinks that leave the install directory. Nothing is fetched unless the user confirms the plan.

use super::run::download_to;
use crate::runtime::fingerprint::sha256_file;
use anyhow::{Context, Result, bail, ensure};
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::AtomicBool;

/// Most bytes one archive may unpack to. Digests are checked first, so this only bounds a bad pin;
/// Ollama's builds with GPU libraries need several GiB.
const MAX_EXTRACTED_BYTES: u64 = 8 << 30;
/// Memory limit for the XZ decoder's dictionary, in KiB.
const XZ_MEMORY_KIB: u32 = 1 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    /// `.tar.gz`: one top-level folder, then the files.
    TarGz,
    /// `.tar.bz2`: one top-level folder, then the files.
    TarBz2,
    /// `.zip`: one top-level folder, then the files.
    Zip,
    /// `.zip` with the files at its root and no top-level folder (llama.cpp's Windows builds).
    FlatZip,
    /// `.zip` with one top-level folder whose `bin` holds these programs. Only they are kept, at the
    /// install root.
    ZipPrograms(&'static [&'static str]),
    /// `.tar.gz` with the files at its root and no top-level folder.
    FlatTarGz,
    /// `.tar.zst` with the files at its root and no top-level folder (Ollama's Linux builds).
    FlatTarZst,
    /// `.tar.xz` with the files at its root and no top-level folder (zls).
    FlatTarXz,
    /// The download is the executable itself, saved under this plain file name.
    Binary(&'static str),
    /// The download is the gzip-compressed executable, saved under this plain file name.
    Gz(&'static str),
}

/// One release archive for one platform.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Asset {
    /// Platform key from [`current_platform`].
    pub platform: &'static str,
    pub url: &'static str,
    /// Lowercase hex SHA-256 of the archive, copied from the project's `SHASUMS256.txt`.
    pub sha256: &'static str,
    pub format: Format,
}

/// A pinned release: which archive to fetch per platform, and where the program lands once the
/// top-level folder is removed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Prebuilt {
    pub version: &'static str,
    /// Program path relative to the install directory, such as `bin/node`.
    pub binary: &'static str,
    pub assets: &'static [Asset],
}

impl Prebuilt {
    /// The archive for `platform`, if this release ships one.
    pub fn asset(&self, platform: &str) -> Option<&'static Asset> {
        self.assets.iter().find(|asset| asset.platform == platform)
    }
}

/// Platform key of the running machine, or `None` when no prebuilt archive exists for it.
pub fn current_platform() -> Option<&'static str> {
    let target_env = if cfg!(target_env = "gnu") {
        "gnu"
    } else if cfg!(target_env = "musl") {
        "musl"
    } else {
        ""
    };
    platform_key(std::env::consts::OS, std::env::consts::ARCH, target_env)
}

fn platform_key(os: &str, arch: &str, target_env: &str) -> Option<&'static str> {
    match (os, arch, target_env) {
        ("macos", "aarch64", _) => Some("darwin-arm64"),
        ("macos", "x86_64", _) => Some("darwin-x64"),
        ("linux", "x86_64", "gnu") => Some("linux-x64"),
        ("linux", "aarch64", "gnu") => Some("linux-arm64"),
        ("linux", "x86_64", "musl") => Some("linux-x64-musl"),
        ("linux", "aarch64", "musl") => Some("linux-arm64-musl"),
        ("windows", "x86_64", _) => Some("win32-x64"),
        ("windows", "aarch64", _) => Some("win32-arm64"),
        _ => None,
    }
}

// Portable CPU builds from rhasspy/espeak-ng. Keep the DLLs and voice data beside the executables,
// rather than running a machine-wide installer or relying on a refreshed PATH. The release's
// `linux_aarch64.tar.gz` holds x86-64 binaries, so Linux arm64 (like macOS and musl) builds from
// source instead (`super::espeak::SOURCE`). Linux x64 needs glibc 2.29+; Windows needs the MSVC
// runtime (VCRUNTIME140.dll).
pub const ESPEAK_NG: Prebuilt = Prebuilt {
    version: "2023.9.7-4",
    // Linux speak-ng links the engine into the executable; no LD_LIBRARY_PATH needed.
    binary: if cfg!(windows) {
        "bin/espeak-ng.exe"
    } else {
        "bin/speak-ng"
    },
    assets: &[
        Asset {
            platform: "linux-x64",
            url: "https://github.com/rhasspy/espeak-ng/releases/download/2023.9.7-4/linux_x64.tar.gz",
            sha256: "dc550db64afba38cb4fe551ee85c2b15947ae729faa837c2399bea5864e507cb",
            format: Format::TarGz,
        },
        Asset {
            platform: "win32-x64",
            url: "https://github.com/rhasspy/espeak-ng/releases/download/2023.9.7-4/windows_amd64.zip",
            sha256: "c0cd643e0e67973d26449433855cce17b39ac8b87a5c0ce72fb59b9f0cf29f46",
            format: Format::Zip,
        },
        // No Arm64 Windows build exists: the same x64 archive, run through Windows 11 x64
        // emulation (Windows 10 on Arm cannot run it). Setup says so; the health probe proves it.
        Asset {
            platform: "win32-arm64",
            url: "https://github.com/rhasspy/espeak-ng/releases/download/2023.9.7-4/windows_amd64.zip",
            sha256: "c0cd643e0e67973d26449433855cce17b39ac8b87a5c0ce72fb59b9f0cf29f46",
            format: Format::Zip,
        },
    ],
};

/// whisper.cpp 1.9.5 (`whisper-cli`), from CI build b5454: the exact commit tagged v1.9.5, whose
/// release page carries no binaries. Digests are the release's asset digests. Linux builds keep
/// the CPU libraries beside the CLI (RUNPATH `$ORIGIN`, relative `.so` symlinks) and need glibc
/// 2.34+; Windows builds keep their DLLs in `Release/` and need the MSVC runtime. whisper.cpp
/// publishes no macOS or musl CLI, so those platforms use Homebrew or a manual build.
pub const WHISPER_CPP: Prebuilt = Prebuilt {
    version: "1.9.5",
    binary: if cfg!(windows) {
        "whisper-cli.exe"
    } else {
        "whisper-cli"
    },
    assets: &[
        Asset {
            platform: "linux-x64",
            url: "https://github.com/ggml-org/whisper.cpp/releases/download/b5454/whisper-bin-ubuntu-x64.tar.gz",
            sha256: "a72becf15d7917f990f6313867a52638b82b7f9ef237fb0c980dac56a135781c",
            format: Format::TarGz,
        },
        Asset {
            platform: "linux-arm64",
            url: "https://github.com/ggml-org/whisper.cpp/releases/download/b5454/whisper-bin-ubuntu-arm64.tar.gz",
            sha256: "6b95ebfc60447df48e70ef00a73bdc3f41679ed2d01ef465827206a2ff325149",
            format: Format::TarGz,
        },
        Asset {
            platform: "win32-x64",
            url: "https://github.com/ggml-org/whisper.cpp/releases/download/b5454/whisper-bin-x64.zip",
            sha256: "6ba69e3482d7826214f90a6a9c84ca07782aec1e1d0c6a7c30c994fd5d816ccb",
            format: Format::Zip,
        },
        Asset {
            platform: "win32-arm64",
            url: "https://github.com/ggml-org/whisper.cpp/releases/download/b5454/whisper-bin-win-cpu-arm64.zip",
            sha256: "28c37e7b598c3d9bbfef94f3bd67f2ee6f12b7c86f3da5edcf5e4308d615ff6d",
            format: Format::Zip,
        },
    ],
};

/// Ollama 0.40.26, for computers without Homebrew. Digests are the release's asset digests.
/// The Linux builds need glibc and find their libraries through `../lib/ollama`, so `bin` is kept.
/// There is no musl build.
pub const OLLAMA: Prebuilt = Prebuilt {
    version: "0.40.26",
    binary: if cfg!(windows) {
        "ollama.exe"
    } else if cfg!(target_os = "linux") {
        "bin/ollama"
    } else {
        "ollama"
    },
    assets: &[
        Asset {
            platform: "darwin-arm64",
            url: "https://github.com/ollama/ollama/releases/download/v0.40.26/ollama-darwin.tgz",
            sha256: "9398294c675959cbe0e01aa87682dc01efd36a38d307eaa7ce1ba4bae040ab3c",
            format: Format::FlatTarGz,
        },
        Asset {
            platform: "darwin-x64",
            url: "https://github.com/ollama/ollama/releases/download/v0.40.26/ollama-darwin.tgz",
            sha256: "9398294c675959cbe0e01aa87682dc01efd36a38d307eaa7ce1ba4bae040ab3c",
            format: Format::FlatTarGz,
        },
        Asset {
            platform: "win32-arm64",
            url: "https://github.com/ollama/ollama/releases/download/v0.40.26/ollama-windows-arm64.zip",
            sha256: "fe1fd4d173883f2f4cc2dee2b33df05412afdc7ca4635690a3048aaa67687984",
            format: Format::FlatZip,
        },
        Asset {
            platform: "win32-x64",
            url: "https://github.com/ollama/ollama/releases/download/v0.40.26/ollama-windows-amd64.zip",
            sha256: "29af00634c3e9122d0c48bc4973b96b5a1fd62ce359b0a25043c36c522bfc891",
            format: Format::FlatZip,
        },
        Asset {
            platform: "linux-x64",
            url: "https://github.com/ollama/ollama/releases/download/v0.40.26/ollama-linux-amd64.tar.zst",
            sha256: "af4d3fd9162092b20626fcf1c28903d45fffe4b32a58a10343121467122a802d",
            format: Format::FlatTarZst,
        },
        Asset {
            platform: "linux-arm64",
            url: "https://github.com/ollama/ollama/releases/download/v0.40.26/ollama-linux-arm64.tar.zst",
            sha256: "9be76f2e6c315b9d60b4a4bdcf6620e91bb742ab238f0daffb71a4c8e110aaaa",
            format: Format::FlatTarZst,
        },
    ],
};

const FFMPEG_PROGRAM: &str = if cfg!(windows) {
    "ffmpeg.exe"
} else {
    "ffmpeg"
};
const FFPROBE_PROGRAM: &str = if cfg!(windows) {
    "ffprobe.exe"
} else {
    "ffprobe"
};

/// Static GPL builds from the ffmpeg-static project's release `b6.1.1`. That is its release name:
/// the FFmpeg version inside differs per platform. Digests are the release's asset digests. The
/// Linux builds are fully static, so they also serve musl. That project has no Windows Arm64 build:
/// it comes from BtbN/FFmpeg-Builds, whose one zip also holds ffprobe. BtbN deletes daily builds
/// after two weeks and month-end builds after two years, so pin only month-end tags.
pub const FFMPEG: Prebuilt = Prebuilt {
    version: "b6.1.1",
    binary: FFMPEG_PROGRAM,
    assets: &[
        Asset {
            platform: "darwin-arm64",
            url: "https://github.com/eugeneware/ffmpeg-static/releases/download/b6.1.1/ffmpeg-darwin-arm64.gz",
            sha256: "8923876afa8db5585022d7860ec7e589af192f441c56793971276d450ed3bbfa",
            format: Format::Gz(FFMPEG_PROGRAM),
        },
        Asset {
            platform: "darwin-x64",
            url: "https://github.com/eugeneware/ffmpeg-static/releases/download/b6.1.1/ffmpeg-darwin-x64.gz",
            sha256: "929b375c1182d956c51f7ac25e0b2b0411fb01f6f407aa15c9758efeb4242106",
            format: Format::Gz(FFMPEG_PROGRAM),
        },
        Asset {
            platform: "linux-x64",
            url: "https://github.com/eugeneware/ffmpeg-static/releases/download/b6.1.1/ffmpeg-linux-x64.gz",
            sha256: "bfe8a8fc511530457b528c48d77b5737527b504a3797a9bc4866aeca69c2dffa",
            format: Format::Gz(FFMPEG_PROGRAM),
        },
        Asset {
            platform: "linux-arm64",
            url: "https://github.com/eugeneware/ffmpeg-static/releases/download/b6.1.1/ffmpeg-linux-arm64.gz",
            sha256: "754a678672298bc68156adff58aa7385a592c2b30b1d0ae8750c45c915c4bac0",
            format: Format::Gz(FFMPEG_PROGRAM),
        },
        Asset {
            platform: "linux-x64-musl",
            url: "https://github.com/eugeneware/ffmpeg-static/releases/download/b6.1.1/ffmpeg-linux-x64.gz",
            sha256: "bfe8a8fc511530457b528c48d77b5737527b504a3797a9bc4866aeca69c2dffa",
            format: Format::Gz(FFMPEG_PROGRAM),
        },
        Asset {
            platform: "linux-arm64-musl",
            url: "https://github.com/eugeneware/ffmpeg-static/releases/download/b6.1.1/ffmpeg-linux-arm64.gz",
            sha256: "754a678672298bc68156adff58aa7385a592c2b30b1d0ae8750c45c915c4bac0",
            format: Format::Gz(FFMPEG_PROGRAM),
        },
        Asset {
            platform: "win32-x64",
            url: "https://github.com/eugeneware/ffmpeg-static/releases/download/b6.1.1/ffmpeg-win32-x64.gz",
            sha256: "8883a3dffbd0a16cf4ef95206ea05283f78908dbfb118f73c83f4951dcc06d77",
            format: Format::Gz(FFMPEG_PROGRAM),
        },
        Asset {
            platform: "win32-arm64",
            url: "https://github.com/BtbN/FFmpeg-Builds/releases/download/autobuild-2026-11-30-12-45/ffmpeg-n8.1.3-1018-g945159fc5b-winarm64-gpl-8.1.zip",
            sha256: "2c33782b84f6f6693a6a850a0905cfe570cc49016514c72c4c20b71ae52bfdd8",
            format: Format::ZipPrograms(&["ffmpeg.exe", "ffprobe.exe"]),
        },
    ],
};

/// `ffprobe` from the same release as [`FFMPEG`]; setup installs the two together. Windows Arm64 has
/// no entry because its FFmpeg archive already holds both.
pub const FFPROBE: Prebuilt = Prebuilt {
    version: "b6.1.1",
    binary: FFPROBE_PROGRAM,
    assets: &[
        Asset {
            platform: "darwin-arm64",
            url: "https://github.com/eugeneware/ffmpeg-static/releases/download/b6.1.1/ffprobe-darwin-arm64.gz",
            sha256: "d986a8ec7b030899fe66a8a288ed809a3543338705a3ce178cfb85869c5d80be",
            format: Format::Gz(FFPROBE_PROGRAM),
        },
        Asset {
            platform: "darwin-x64",
            url: "https://github.com/eugeneware/ffmpeg-static/releases/download/b6.1.1/ffprobe-darwin-x64.gz",
            sha256: "d4da574d6e2e197bd259b47d69cf262df9e312af24ad960444f6d806d3d4c186",
            format: Format::Gz(FFPROBE_PROGRAM),
        },
        Asset {
            platform: "linux-x64",
            url: "https://github.com/eugeneware/ffmpeg-static/releases/download/b6.1.1/ffprobe-linux-x64.gz",
            sha256: "25d9b6ccb05e3d9de9e04e31e2506d8dd7f9f0418981965ac6df12e8d3afd067",
            format: Format::Gz(FFPROBE_PROGRAM),
        },
        Asset {
            platform: "linux-arm64",
            url: "https://github.com/eugeneware/ffmpeg-static/releases/download/b6.1.1/ffprobe-linux-arm64.gz",
            sha256: "2ab6aba60ee84412dff9188720703376cb4e7aaf7e0b5e43aa8249f2acae5bf8",
            format: Format::Gz(FFPROBE_PROGRAM),
        },
        Asset {
            platform: "linux-x64-musl",
            url: "https://github.com/eugeneware/ffmpeg-static/releases/download/b6.1.1/ffprobe-linux-x64.gz",
            sha256: "25d9b6ccb05e3d9de9e04e31e2506d8dd7f9f0418981965ac6df12e8d3afd067",
            format: Format::Gz(FFPROBE_PROGRAM),
        },
        Asset {
            platform: "linux-arm64-musl",
            url: "https://github.com/eugeneware/ffmpeg-static/releases/download/b6.1.1/ffprobe-linux-arm64.gz",
            sha256: "2ab6aba60ee84412dff9188720703376cb4e7aaf7e0b5e43aa8249f2acae5bf8",
            format: Format::Gz(FFPROBE_PROGRAM),
        },
        Asset {
            platform: "win32-x64",
            url: "https://github.com/eugeneware/ffmpeg-static/releases/download/b6.1.1/ffprobe-win32-x64.gz",
            sha256: "f309e6223ad89d2fe54bccd420a7709b66fd27540674e92309578ed491a43c8d",
            format: Format::Gz(FFPROBE_PROGRAM),
        },
    ],
};

/// Node.js 22 LTS (arm64 musl from Node unofficial-builds); both sources publish SHASUMS256.txt.
/// Its `bin/npm` is a relative symlink, so links are kept.
pub const NODE: Prebuilt = Prebuilt {
    version: "22.23.3",
    binary: if cfg!(windows) {
        "node.exe"
    } else {
        "bin/node"
    },
    assets: &[
        Asset {
            platform: "darwin-arm64",
            url: "https://nodejs.org/dist/v22.23.3/node-v22.23.3-darwin-arm64.tar.gz",
            sha256: "23b25245dcfb9af7262f8ff142e9e2e0af025368117329e7a7458a51e5922f53",
            format: Format::TarGz,
        },
        Asset {
            platform: "darwin-x64",
            url: "https://nodejs.org/dist/v22.23.3/node-v22.23.3-darwin-x64.tar.gz",
            sha256: "8a677b0219178efd6eb0e475457c4afb452b521a92f6e67845a73bd85727f2a8",
            format: Format::TarGz,
        },
        Asset {
            platform: "linux-x64",
            url: "https://nodejs.org/dist/v22.23.3/node-v22.23.3-linux-x64.tar.gz",
            sha256: "1084aa36196bba4c3a5e69a1ee388a6e4ff729dad09445fbcd434b28fe3c24af",
            format: Format::TarGz,
        },
        Asset {
            platform: "linux-arm64",
            url: "https://nodejs.org/dist/v22.23.3/node-v22.23.3-linux-arm64.tar.gz",
            sha256: "5ced2d48d1d7198739b7f86804de0171aefb6823b684b12341d3321afc3cb0b2",
            format: Format::TarGz,
        },
        Asset {
            platform: "linux-x64-musl",
            url: "https://nodejs.org/dist/v22.23.3/node-v22.23.3-linux-x64-musl.tar.gz",
            sha256: "633f49a4f388c5f9564d56d9c0f5ffa394346d92ca0076fe21cf776ece1988bc",
            format: Format::TarGz,
        },
        Asset {
            platform: "linux-arm64-musl",
            url: "https://unofficial-builds.nodejs.org/download/release/v22.23.3/node-v22.23.3-linux-arm64-musl.tar.gz",
            sha256: "8cec03a498d883739d1dc9b924fda2f86944705b54ac707bf48a637483774c70",
            format: Format::TarGz,
        },
        Asset {
            platform: "win32-x64",
            url: "https://nodejs.org/dist/v22.23.3/node-v22.23.3-win-x64.zip",
            sha256: "2b0ff57b049cda1bbcea2240eec20467018713c1efe1f7360c2681859b90ed71",
            format: Format::Zip,
        },
        Asset {
            platform: "win32-arm64",
            url: "https://nodejs.org/dist/v22.23.3/node-v22.23.3-win-arm64.zip",
            sha256: "33dad22e4cef5ee8f9fbb1b0d037fdacd0e56d12a4580f0d63f68b894deab535",
            format: Format::Zip,
        },
    ],
};

/// Bun 1.4.3, from its GitHub release. The zip holds one `bun` executable.
pub const BUN: Prebuilt = Prebuilt {
    version: "1.4.3",
    binary: if cfg!(windows) { "bun.exe" } else { "bun" },
    assets: &[
        Asset {
            platform: "darwin-arm64",
            url: "https://github.com/oven-sh/bun/releases/download/bun-v1.4.3/bun-darwin-aarch64.zip",
            sha256: "80afd4c069b46a6fa8f3ec520bebc750a7843e4a8d5b9583d29ad436c00a3403",
            format: Format::Zip,
        },
        Asset {
            platform: "darwin-x64",
            url: "https://github.com/oven-sh/bun/releases/download/bun-v1.4.3/bun-darwin-x64.zip",
            sha256: "62660e6438eb872278877acca77e1152d5d031324df368d4a81b428211489d2d",
            format: Format::Zip,
        },
        Asset {
            platform: "linux-x64",
            url: "https://github.com/oven-sh/bun/releases/download/bun-v1.4.3/bun-linux-x64.zip",
            sha256: "3e730528d89775f03f87f05c06787c4df4099d0a37f3f252e7b829cb23816e18",
            format: Format::Zip,
        },
        Asset {
            platform: "linux-arm64",
            url: "https://github.com/oven-sh/bun/releases/download/bun-v1.4.3/bun-linux-aarch64.zip",
            sha256: "efa9813da5ed72423bf847f916e8d2c47c0d776add972354026a75e10da9aa21",
            format: Format::Zip,
        },
        Asset {
            platform: "linux-x64-musl",
            url: "https://github.com/oven-sh/bun/releases/download/bun-v1.4.3/bun-linux-x64-musl-baseline.zip",
            sha256: "4b5b0b5503f6ebf15161e8c56eb5a263134c05cd98a86dc11ee43ac5bda9862e",
            format: Format::Zip,
        },
        Asset {
            platform: "linux-arm64-musl",
            url: "https://github.com/oven-sh/bun/releases/download/bun-v1.4.3/bun-linux-aarch64-musl.zip",
            sha256: "8de8a0003cc2707bb555887e3d450e24e1edf3f605f491393e89ed61a8853420",
            format: Format::Zip,
        },
        Asset {
            platform: "win32-x64",
            url: "https://github.com/oven-sh/bun/releases/download/bun-v1.4.3/bun-windows-x64-baseline.zip",
            sha256: "d7a7d3eb216614544aab0cde2d8d9f2e4e87839bf5a30a1cd11d077f02d84e0c",
            format: Format::Zip,
        },
        Asset {
            platform: "win32-arm64",
            url: "https://github.com/oven-sh/bun/releases/download/bun-v1.4.3/bun-windows-aarch64.zip",
            sha256: "5e8f142ef722cbc9f67dc068a166e46ee72be8307b38cac7186589d2face668f",
            format: Format::Zip,
        },
    ],
};

/// uv 0.13.1, from its GitHub release. The tarball holds `uv` and `uvx`.
pub const UV: Prebuilt = Prebuilt {
    version: "0.13.1",
    binary: if cfg!(windows) { "uv.exe" } else { "uv" },
    assets: &[
        Asset {
            platform: "darwin-arm64",
            url: "https://github.com/astral-sh/uv/releases/download/0.13.1/uv-aarch64-apple-darwin.tar.gz",
            sha256: "cfe454573412ff7380d15fc7dae5997ab53ffce72fce0a78e91ddbc84001acd2",
            format: Format::TarGz,
        },
        Asset {
            platform: "darwin-x64",
            url: "https://github.com/astral-sh/uv/releases/download/0.13.1/uv-x86_64-apple-darwin.tar.gz",
            sha256: "bb7b805bdcf3d0bc8c74ceb94569e6b3e8aa35bd492acdbb9d46bf46d9d4ff6b",
            format: Format::TarGz,
        },
        Asset {
            platform: "linux-x64",
            url: "https://github.com/astral-sh/uv/releases/download/0.13.1/uv-x86_64-unknown-linux-gnu.tar.gz",
            sha256: "eadd9d27c134ab5ac1ffd4473b97a741407f3ea238288f03121fc4deddf90220",
            format: Format::TarGz,
        },
        Asset {
            platform: "linux-arm64",
            url: "https://github.com/astral-sh/uv/releases/download/0.13.1/uv-aarch64-unknown-linux-gnu.tar.gz",
            sha256: "9041c73c99fdc5892cf128140beb354eca9231d502068cc36e6cb53a8e59ad14",
            format: Format::TarGz,
        },
        Asset {
            platform: "linux-x64-musl",
            url: "https://github.com/astral-sh/uv/releases/download/0.13.1/uv-x86_64-unknown-linux-musl.tar.gz",
            sha256: "6c86040a8f045ab9adc9e3ec4cdafa03fd00e9a988ed2bf28971c7fc2d0debd0",
            format: Format::TarGz,
        },
        Asset {
            platform: "linux-arm64-musl",
            url: "https://github.com/astral-sh/uv/releases/download/0.13.1/uv-aarch64-unknown-linux-musl.tar.gz",
            sha256: "345a8308e4d1835cdfaadf692836fd3137a6d45864773f05ad7bf59442b1ba16",
            format: Format::TarGz,
        },
        Asset {
            platform: "win32-x64",
            url: "https://github.com/astral-sh/uv/releases/download/0.13.1/uv-x86_64-pc-windows-msvc.zip",
            sha256: "3b2661a463a5baea7f5076ea2b25ab71d77f36a6c0d809e5350651792f80a672",
            format: Format::FlatZip,
        },
        Asset {
            platform: "win32-arm64",
            url: "https://github.com/astral-sh/uv/releases/download/0.13.1/uv-aarch64-pc-windows-msvc.zip",
            sha256: "ec7846a5939b4654afee24f2d82bf6fde71bd7a6952d7748f1135ab301dd0a49",
            format: Format::FlatZip,
        },
    ],
};

/// llama.cpp b11669 (llama-server), from its GitHub release. Windows x64 ships the server flat at
/// the archive root; Linux x64 wraps it in one folder. Both digests were checked against the
/// release's asset digests.
pub const LLAMA_CPP: Prebuilt = Prebuilt {
    version: "b11669",
    binary: if cfg!(windows) {
        "llama-server.exe"
    } else {
        "llama-server"
    },
    assets: &[
        Asset {
            platform: "win32-x64",
            url: "https://github.com/ggml-org/llama.cpp/releases/download/b11669/llama-b11669-bin-win-cpu-x64.zip",
            sha256: "37b3efcf962847ca869745fd4ccf7f5e7e8dacfeff9fa3523b4ca8cdc66d632b",
            format: Format::FlatZip,
        },
        Asset {
            platform: "linux-x64",
            url: "https://github.com/ggml-org/llama.cpp/releases/download/b11669/llama-b11669-bin-ubuntu-x64.tar.gz",
            sha256: "cf07c1c112d709bd67e522017471de57ed0ec8bea031d732c5422351c07f65ac",
            format: Format::TarGz,
        },
    ],
};

/// stable-diffusion.cpp `master-1106-532d2c1` (`sd-server`), from its GitHub release. Every archive
/// holds the server and its shared libraries flat at the root (no symlinks); the digests are the
/// release's asset digests. These are the CPU (Linux, Windows) and Metal (macOS arm64) builds;
/// Vulkan, CUDA and ROCm builds from the same release can be used through `DIAL_SD_SERVER`.
pub const SD_CPP: Prebuilt = Prebuilt {
    version: "master-1106-532d2c1",
    binary: if cfg!(windows) {
        "sd-server.exe"
    } else {
        "sd-server"
    },
    assets: &[
        Asset {
            platform: "darwin-arm64",
            url: "https://github.com/leejet/stable-diffusion.cpp/releases/download/master-1106-532d2c1/sd-master-532d2c1-bin-Darwin-macOS-26.7.2-arm64.zip",
            sha256: "8146d6ffc75f8ff8f64b62a80fffee8fb714ab65e368e202084135fa07cc6f36",
            format: Format::FlatZip,
        },
        Asset {
            platform: "linux-x64",
            url: "https://github.com/leejet/stable-diffusion.cpp/releases/download/master-1106-532d2c1/sd-master-532d2c1-bin-Linux-Ubuntu-26.04-x86_64.zip",
            sha256: "0a02f7f51feb0691128f60cf6ff1c686ec23089561cfe7c3b72645f446646e13",
            format: Format::FlatZip,
        },
        Asset {
            platform: "win32-x64",
            url: "https://github.com/leejet/stable-diffusion.cpp/releases/download/master-1106-532d2c1/sd-master-532d2c1-bin-win-cpu-x64.zip",
            sha256: "abef332cfca7861cc567910e79bedb70bfb2920bb4eedac97fcbb6db477f1596",
            format: Format::FlatZip,
        },
    ],
};

/// MLX-Serve 26.11.3 (`mlx-serve`), from its GitHub release: the command-line server with its MLX
/// libraries in `lib/` under one top-level folder. Built for macOS on Apple Silicon only; the
/// digest is the release's asset digest.
pub const MLX_SERVE: Prebuilt = Prebuilt {
    version: "26.11.3",
    binary: "mlx-serve",
    assets: &[Asset {
        platform: "darwin-arm64",
        url: "https://github.com/ddalcu/mlx-serve/releases/download/v26.11.3/mlx-serve-bin-macos-arm64.tar.gz",
        sha256: "a45db31a0a670dc551ed2f220719dc991a2ca13aaae9ec7d2a857625da7f32e4",
        format: Format::TarGz,
    }],
};

/// Every platform key; for archives that hold no native code and run on all of them.
macro_rules! portable_assets {
    ($url:literal, $sha256:literal, $format:expr) => {
        &[
            portable_assets!(@one "darwin-arm64", $url, $sha256, $format),
            portable_assets!(@one "darwin-x64", $url, $sha256, $format),
            portable_assets!(@one "linux-x64", $url, $sha256, $format),
            portable_assets!(@one "linux-arm64", $url, $sha256, $format),
            portable_assets!(@one "linux-x64-musl", $url, $sha256, $format),
            portable_assets!(@one "linux-arm64-musl", $url, $sha256, $format),
            portable_assets!(@one "win32-x64", $url, $sha256, $format),
            portable_assets!(@one "win32-arm64", $url, $sha256, $format),
        ]
    };
    (@one $platform:literal, $url:literal, $sha256:literal, $format:expr) => {
        Asset {
            platform: $platform,
            url: $url,
            sha256: $sha256,
            format: $format,
        }
    };
}

/// Eclipse JDT LS 1.63.0 from download.eclipse.org; the digest matches the milestone's published
/// `.sha256`. One Java archive for every platform, files at its root (`bin/`, `plugins/`,
/// `config_*`). Its upstream launcher is `bin/jdtls` (Python 3, `#!/usr/bin/env python3`) or
/// `bin/jdtls.bat` (runs `python`); both start Java 21+ from `JAVA_HOME` or `PATH`.
pub const JDTLS: Prebuilt = Prebuilt {
    version: "1.63.0",
    binary: if cfg!(windows) {
        "bin/jdtls.bat"
    } else {
        "bin/jdtls"
    },
    assets: portable_assets!(
        "https://download.eclipse.org/jdtls/milestones/1.63.0/jdt-language-server-1.63.0-202610191322.tar.gz",
        "b1f2abe0b3cccb462cf64fb4a5587c7d09df60cf8be7748b152cbd89d018bdc4",
        Format::FlatTarGz
    ),
};

/// ElixirLS 0.31.1 from its GitHub release (the release's asset digest). The zip holds only the
/// launcher scripts and a Mix installer, files at its root; the installer builds ElixirLS with the
/// user's Elixir (1.16+) and Erlang/OTP, fetching it with git, into Mix's install cache.
pub const ELIXIR_LS: Prebuilt = Prebuilt {
    version: "0.31.1",
    binary: if cfg!(windows) {
        "language_server.bat"
    } else {
        "language_server.sh"
    },
    assets: portable_assets!(
        "https://github.com/elixir-lsp/elixir-ls/releases/download/v0.31.1/elixir-ls-v0.31.1.zip",
        "bac08322ea3698157eb2373bb5b65e38c15df9dd41e1c06f142f874367fa472f",
        Format::FlatZip
    ),
};

/// Downloads `asset` into `dest` (the install directory). The archive goes to a `.download` file
/// beside `dest`, is checked against its pinned digest, unpacked into `<dest>.part`, and only then
/// replaces `dest`. Any failure leaves no partial install behind.
pub fn fetch(
    asset: &Asset,
    dest: &Path,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(&str),
) -> Result<()> {
    fetch_together(&[asset], dest, cancel, progress)
}

/// [`fetch`] for several downloads that share `dest`: all are verified and unpacked before any of
/// them is installed.
pub(super) fn fetch_together(
    assets: &[&Asset],
    dest: &Path,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(&str),
) -> Result<()> {
    let parent = dest.parent().context("install directory has no parent")?;
    fs::create_dir_all(parent).with_context(|| format!("creating {}", parent.display()))?;
    let name = dest
        .file_name()
        .context("install directory has no name")?
        .to_string_lossy()
        .into_owned();
    let archive = parent.join(format!("{name}.download"));
    let staging = parent.join(format!("{name}.part"));
    let result: Result<()> = (|| {
        let _ = fs::remove_dir_all(&staging);
        fs::create_dir_all(&staging)?;
        for asset in assets {
            progress(&format!("downloading {}", asset.url));
            download_to(asset.url, &archive, 0, cancel, progress)?;
            progress("Verifying archive checksum…");
            let got = sha256_file(&archive)?;
            ensure!(
                got == asset.sha256,
                "download checksum mismatch: expected {}, got {got}",
                asset.sha256
            );
            progress("Archive verified (SHA-256). Unpacking…");
            unpack(&archive, asset.format, &staging)?;
            // Large archives unpack for a while; a stop in that time must not install anything.
            ensure!(
                !cancel.load(std::sync::atomic::Ordering::Acquire),
                "cancelled while unpacking {}",
                asset.url
            );
        }
        progress(&format!("Installing into {}…", dest.display()));
        let _ = fs::remove_dir_all(dest);
        fs::rename(&staging, dest).with_context(|| format!("installing {}", dest.display()))?;
        Ok(())
    })();
    let _ = fs::remove_file(&archive);
    if result.is_err() {
        let _ = fs::remove_dir_all(&staging);
    }
    result
}

pub(super) struct ArchiveSource<'a> {
    pub url: &'a str,
    pub digest: &'a str,
    pub format: Format,
}

/// Replace a Dial-owned archive through a unique staging tree. Verify the digest and the expected
/// executable before taking the old installation out of service; keep it if publishing fails.
pub(super) fn fetch_update(
    ArchiveSource {
        url,
        digest,
        format,
    }: ArchiveSource<'_>,
    dest: &Path,
    binary: &Path,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(&str),
    validate: impl FnOnce(&Path) -> Result<()>,
) -> Result<()> {
    let parent = dest.parent().context("install directory has no parent")?;
    let staging = tempfile::tempdir_in(parent)?;
    let archive = staging.path().join("download");
    progress(&format!("downloading {url}"));
    download_to(url, &archive, 0, cancel, progress)?;
    progress("Verifying archive checksum…");
    ensure!(
        sha256_file(&archive)? == digest,
        "download checksum mismatch"
    );
    progress("Archive verified (SHA-256). Unpacking and validating update…");
    stage_update(&archive, format, dest, binary, staging, cancel, validate)
}

pub(super) fn stage_update(
    archive: &Path,
    format: Format,
    dest: &Path,
    binary: &Path,
    staging: tempfile::TempDir,
    cancel: &AtomicBool,
    validate: impl FnOnce(&Path) -> Result<()>,
) -> Result<()> {
    let unpacked = staging.path().join("unpacked");
    fs::create_dir(&unpacked)?;
    unpack(archive, format, &unpacked)?;
    let expected = unpacked.join(binary);
    ensure!(
        crate::platform::fs::is_executable(&expected)
            && expected
                .canonicalize()?
                .starts_with(unpacked.canonicalize()?),
        "verified archive does not contain its expected executable: {}",
        binary.display()
    );
    ensure!(
        !cancel.load(std::sync::atomic::Ordering::Acquire),
        "update cancelled"
    );
    validate(&expected)?;
    ensure!(
        !cancel.load(std::sync::atomic::Ordering::Acquire),
        "update cancelled"
    );
    let old = staging.path().join("previous");
    fs::rename(dest, &old).context("backing up active installation")?;
    if let Err(error) = fs::rename(&unpacked, dest) {
        if let Err(restore) = fs::rename(&old, dest) {
            let kept = staging.keep();
            bail!(
                "could not publish update ({error}) or restore it ({restore}); prior install kept at {}",
                kept.join("previous").display()
            );
        }
        return Err(error)
            .context("publishing verified installation (the previous version was restored)");
    }
    Ok(())
}

/// The path inside the archive without its top-level folder. `None` for that folder itself.
/// Anything that is not a plain name (`..`, absolute paths, prefixes) is an error.
pub(super) fn inside_top(raw: &Path, top_folder: bool) -> Result<Option<PathBuf>> {
    let mut parts = Vec::new();
    for component in raw.components() {
        match component {
            Component::Normal(part) => parts.push(part),
            Component::CurDir => {}
            _ => bail!("unsafe path in archive: {}", raw.display()),
        }
    }
    let rest = if top_folder {
        if parts.len() <= 1 {
            return Ok(None);
        }
        &parts[1..]
    } else {
        &parts[..]
    };
    if rest.is_empty() {
        return Ok(None);
    }
    Ok(Some(rest.iter().collect()))
}

/// Whether a symlink at `link_at` (relative to the install directory) with target `target`
/// stays inside the install directory. Checked lexically, before anything is created.
fn link_stays_inside(link_at: &Path, target: &Path) -> bool {
    let mut depth: usize = link_at.components().count().saturating_sub(1);
    for component in target.components() {
        match component {
            Component::Normal(_) => depth += 1,
            Component::CurDir => {}
            Component::ParentDir => {
                if depth == 0 {
                    return false;
                }
                depth -= 1;
            }
            _ => return false,
        }
    }
    true
}

/// Unpacks a verified download in `format` into the existing directory `dest`.
pub(super) fn unpack(archive: &Path, format: Format, dest: &Path) -> Result<()> {
    match format {
        Format::TarGz => extract_tar_gz(archive, dest),
        Format::TarBz2 => extract_tar_bz2(archive, dest),
        Format::Zip => extract_zip(archive, dest, true),
        Format::FlatZip => extract_zip(archive, dest, false),
        Format::FlatTarGz => extract_tar(
            flate2::read::GzDecoder::new(File::open(archive)?),
            dest,
            false,
        ),
        Format::FlatTarXz => extract_tar_xz(archive, dest),
        Format::FlatTarZst => extract_tar(
            ruzstd::decoding::StreamingDecoder::new(io::BufReader::new(File::open(archive)?))
                .context("invalid zstd archive")?,
            dest,
            false,
        ),
        Format::ZipPrograms(names) => extract_zip_programs(archive, dest, names),
        Format::Binary(name) => install_binary(File::open(archive)?, dest, name),
        Format::Gz(name) => install_binary(
            flate2::read::GzDecoder::new(File::open(archive)?),
            dest,
            name,
        ),
    }
}

fn extract_tar_gz(archive: &Path, dest: &Path) -> Result<()> {
    extract_tar(
        flate2::read::GzDecoder::new(File::open(archive)?),
        dest,
        true,
    )
}

pub(super) fn extract_tar_bz2(archive: &Path, dest: &Path) -> Result<()> {
    extract_tar(
        bzip2_rs::DecoderReader::new(File::open(archive)?),
        dest,
        true,
    )
}

/// Validate the entire XZ stream before creating any installation files.
fn extract_tar_xz(archive: &Path, dest: &Path) -> Result<()> {
    let parent = archive
        .parent()
        .context("archive has no parent directory")?;
    let mut tar = tempfile::tempfile_in(parent)?;
    let reader = lzma_rust2::XzReader::new_mem_limit(
        io::BufReader::new(File::open(archive)?),
        true,
        XZ_MEMORY_KIB,
    );
    let size = io::copy(&mut reader.take(MAX_EXTRACTED_BYTES + 1), &mut tar)
        .context("invalid xz archive")?;
    ensure!(
        size <= MAX_EXTRACTED_BYTES,
        "archive expands beyond {MAX_EXTRACTED_BYTES} bytes"
    );
    io::Seek::rewind(&mut tar)?;
    extract_tar(tar, dest, false)
}

/// Saves a verified single-file download as the executable `name` inside `dest`.
fn install_binary(program: impl Read, dest: &Path, name: &str) -> Result<()> {
    ensure!(
        inside_top(Path::new(name), false)?.is_some_and(|rel| rel.components().count() == 1),
        "unsafe executable name: {name}"
    );
    let target = dest.join(name);
    let mut file =
        File::create(&target).with_context(|| format!("creating {}", target.display()))?;
    let size = io::copy(&mut program.take(MAX_EXTRACTED_BYTES + 1), &mut file)
        .with_context(|| format!("unpacking {name}"))?;
    ensure!(
        size <= MAX_EXTRACTED_BYTES,
        "download expands beyond {MAX_EXTRACTED_BYTES} bytes"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&target, fs::Permissions::from_mode(0o755))?;
    }
    Ok(())
}

fn extract_tar(reader: impl Read, dest: &Path, top_folder: bool) -> Result<()> {
    let mut tar = tar::Archive::new(reader.take(MAX_EXTRACTED_BYTES));
    tar.set_preserve_permissions(true);
    for entry in tar.entries().context("reading the runtime archive")? {
        let mut entry = entry?;
        let raw = entry.path()?.into_owned();
        let Some(rel) = inside_top(&raw, top_folder)? else {
            continue;
        };
        let target = dest.join(&rel);
        let kind = entry.header().entry_type();
        if kind.is_dir() {
            fs::create_dir_all(&target)?;
        } else if kind.is_file() {
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)?;
            }
            entry.set_preserve_permissions(true);
            entry.unpack(&target)?;
        } else if kind.is_symlink() {
            let link = entry
                .link_name()?
                .context("symlink without a target")?
                .into_owned();
            ensure!(
                link_stays_inside(&rel, &link),
                "symlink leaves the install directory: {}",
                raw.display()
            );
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)?;
            }
            symlink(&link, &target)?;
        } else {
            bail!("unsupported archive entry {kind:?} at {}", raw.display());
        }
    }
    Ok(())
}

#[cfg(unix)]
fn symlink(target: &Path, link: &Path) -> Result<()> {
    std::os::unix::fs::symlink(target, link).with_context(|| format!("creating {}", link.display()))
}

#[cfg(not(unix))]
fn symlink(_target: &Path, link: &Path) -> Result<()> {
    bail!("symlinks are not supported here: {}", link.display())
}

fn extract_zip(archive: &Path, dest: &Path, top_folder: bool) -> Result<()> {
    let file = File::open(archive).with_context(|| format!("reading {}", archive.display()))?;
    let mut zip = zip::ZipArchive::new(file).context("reading the runtime archive")?;
    let mut total: u64 = 0;
    for index in 0..zip.len() {
        let mut entry = zip.by_index(index).context("reading the runtime archive")?;
        let raw = std::path::PathBuf::from(
            entry
                .name()
                .context("the runtime archive has a member name that is not UTF-8")?
                .as_ref(),
        );
        let Some(rel) = inside_top(&raw, top_folder)? else {
            continue;
        };
        let target = dest.join(&rel);
        if entry.is_dir() {
            fs::create_dir_all(&target)?;
            continue;
        }
        if entry
            .unix_mode()
            .is_some_and(|mode| mode & 0o170000 == 0o120000)
        {
            bail!(
                "symlinks are not allowed in this archive: {}",
                raw.display()
            );
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut out =
            File::create(&target).with_context(|| format!("creating {}", target.display()))?;
        total += io::copy(&mut (&mut entry).take(MAX_EXTRACTED_BYTES + 1), &mut out)?;
        ensure!(
            total <= MAX_EXTRACTED_BYTES,
            "archive expands beyond {MAX_EXTRACTED_BYTES} bytes"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = entry.unix_mode().unwrap_or(0o644);
            let mode = if mode & 0o111 != 0 { 0o755 } else { 0o644 };
            fs::set_permissions(&target, fs::Permissions::from_mode(mode))?;
        }
    }
    Ok(())
}

/// Installs `<top folder>/bin/<name>` for each of `names` at the root of `dest`.
fn extract_zip_programs(archive: &Path, dest: &Path, names: &[&str]) -> Result<()> {
    let file = File::open(archive).with_context(|| format!("reading {}", archive.display()))?;
    let mut zip = zip::ZipArchive::new(file).context("reading the runtime archive")?;
    let mut missing = names.to_vec();
    for index in 0..zip.len() {
        let entry = zip.by_index(index).context("reading the runtime archive")?;
        let raw = PathBuf::from(
            entry
                .name()
                .context("the runtime archive has a member name that is not UTF-8")?
                .as_ref(),
        );
        let Some(rel) = inside_top(&raw, true)? else {
            continue;
        };
        let Some(at) = missing
            .iter()
            .position(|name| entry.is_file() && rel == Path::new("bin").join(name))
        else {
            continue;
        };
        install_binary(entry, dest, missing.swap_remove(at))?;
    }
    ensure!(
        missing.is_empty(),
        "the archive does not contain {}",
        missing.join(", ")
    );
    Ok(())
}

#[cfg(test)]
mod tests;
