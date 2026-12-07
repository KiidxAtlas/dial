//! eSpeak NG beyond Homebrew and the pinned rhasspy archives: the pinned source build for
//! platforms without a native prebuilt, what setup says about a build that does not run
//! natively, and how a failed probe is explained.

use super::source_build::{Archive, CmakeSource};

/// eSpeak NG 1.52.0 from its tagged source, built where no native prebuilt exists: macOS without
/// Homebrew, Linux arm64 (rhasspy's `linux_aarch64` archive holds x86-64 binaries), musl Linux,
/// and glibc older than 2.29. Its CMake project fetches sonic over git, so the pinned commit is
/// served from an archive instead. Compiling the voice data needs C and C++ (speechPlayer is always
/// built); audio output, MBROLA and async playback are off because Dial only writes WAV files.
pub(super) const SOURCE: CmakeSource = CmakeSource {
    version: "1.52.0",
    source: Archive {
        url: "https://github.com/espeak-ng/espeak-ng/archive/refs/tags/1.52.0.tar.gz",
        sha256: "bb4338102ff3b49a81423da8a1a158b420124b055b60fa76cfb4b18677130a23",
    },
    deps: &[(
        "sonic-git",
        Archive {
            url: "https://github.com/waywardgeek/sonic/archive/fbf75c3d6d846bad3bb3d456cbc5d07d9fd8c104.tar.gz",
            sha256: "715827b5a39b79e56e44397d7b845910df996d4cca74777b3b61629b1ddc98c1",
        },
    )],
    args: &[
        "-DUSE_ASYNC=OFF",
        "-DUSE_MBROLA=OFF",
        "-DUSE_LIBPCAUDIO=OFF",
        "-DUSE_SPEECHPLAYER=OFF",
        "-DESPEAK_BUILD_MANPAGES=OFF",
        "-DBUILD_TESTING=OFF",
    ],
    binary: "bin/espeak-ng",
    platforms: &[
        "darwin-arm64",
        "darwin-x64",
        "linux-arm64",
        "linux-x64-musl",
        "linux-arm64-musl",
    ],
    // rhasspy's linux_x64 speak-ng links GLIBC_2.29 symbols.
    prebuilt_min_glibc: Some((2, 29)),
    prebuilt_libs: &[],
};

/// Shown in the setup preview when the planned eSpeak build is not native to this machine.
pub(super) fn platform_note() -> Option<&'static str> {
    note_for(super::prebuilt::current_platform())
}

fn note_for(platform: Option<&str>) -> Option<&'static str> {
    match platform {
        Some("win32-arm64") => Some(
            "Note: eSpeak NG publishes no Windows Arm64 build. Dial installs the x64 build, which runs under Windows 11 x64 emulation (Windows 10 on Arm cannot run it) and needs the Microsoft Visual C++ Redistributable.",
        ),
        _ => None,
    }
}

/// Context for an eSpeak probe that could not run: the Windows builds are x64 MSVC programs.
pub(super) fn probe_failure_hint() -> Option<&'static str> {
    hint_for(super::prebuilt::current_platform())
}

fn hint_for(platform: Option<&str>) -> Option<&'static str> {
    match platform {
        Some("win32-arm64") => Some(
            "the x64 eSpeak NG build needs Windows 11 x64 emulation and the Microsoft Visual C++ Redistributable",
        ),
        Some("win32-x64") => {
            Some("eSpeak NG needs the Microsoft Visual C++ Redistributable (VCRUNTIME140.dll)")
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests;
