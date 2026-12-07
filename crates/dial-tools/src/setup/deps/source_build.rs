//! Pinned CMake source builds, for machines where no prebuilt above runs (macOS without
//! Homebrew, musl Linux, glibc older than a prebuilt needs, unlisted CPUs).
//!
//! Needs CMake and a native toolchain (C and C++ compilers, make or ninja) on `PATH`; a `uv`
//! that is already installed can stand in for CMake by running a pinned PyPI wheel. Nothing
//! is installed for the build itself and nothing runs with sudo. sha256-checked archives are
//! unpacked under `<install dir>.build`, built as static Release binaries, installed into a
//! staging prefix there, and only then swapped in for the install directory; the previous
//! install is restored if the swap fails, and the scratch directory is removed either way.
//! Compiled-in paths point at the final install directory.

use super::plan::{Blocked, Fetch, Plan, Step};
use super::prebuilt::{Asset, Format, current_platform};
use super::{Env, Method, Recipe};
use anyhow::{Context, Result, bail, ensure};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

/// CMake run through an existing `uv` when `cmake` is not on `PATH`.
pub const CMAKE_REQUIREMENT: &str = "cmake==4.5.1";

/// Prefix of every source-build [`Plan::method`].
const METHOD_PREFIX: &str = "build from source";

/// A `.tar.gz` source archive with one top-level folder, pinned by SHA-256.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Archive {
    pub url: &'static str,
    pub sha256: &'static str,
}

/// A pinned CMake project and how to build it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CmakeSource {
    pub version: &'static str,
    pub source: Archive,
    /// `FetchContent` dependencies served from pinned archives instead of the network:
    /// `(name, archive)` becomes `-DFETCHCONTENT_SOURCE_DIR_<NAME>=<unpacked dir>`.
    pub deps: &'static [(&'static str, Archive)],
    /// Extra configure arguments, such as `-DWHISPER_BUILD_TESTS=OFF`.
    pub args: &'static [&'static str],
    /// Installed program relative to the install directory, such as `bin/whisper-cli`.
    pub binary: &'static str,
    /// [`current_platform`] keys that build from source. Unlisted architectures (no key) also
    /// do, except on Windows, where this method finds no compiler.
    pub platforms: &'static [&'static str],
    /// The recipe's prebuilt Linux archives need at least this glibc; older hosts build instead.
    pub prebuilt_min_glibc: Option<(u32, u32)>,
    /// System libraries the prebuilt Linux archives load but do not ship (such as
    /// `libgomp.so.1`); hosts without one build instead.
    pub prebuilt_libs: &'static [&'static str],
}

impl CmakeSource {
    /// Whether this machine should build from source rather than skip this method.
    pub fn applies_here(&self) -> bool {
        match current_platform() {
            Some(platform) => self.platforms.contains(&platform) || self.prebuilt_unusable(),
            None => !cfg!(windows),
        }
    }

    /// On glibc hosts: the prebuilt needs a newer glibc or a library this system lacks.
    fn prebuilt_unusable(&self) -> bool {
        let Some(host) = host_glibc() else {
            return false;
        };
        self.prebuilt_min_glibc.is_some_and(|min| host < min) || !self.missing_libs().is_empty()
    }

    fn missing_libs(&self) -> Vec<&'static str> {
        self.prebuilt_libs
            .iter()
            .copied()
            .filter(|name| !system_library(name))
            .collect()
    }
}

/// Whether `name` is in one of the system library directories the dynamic loader searches.
fn system_library(name: &str) -> bool {
    let triple = format!("{}-linux-gnu", std::env::consts::ARCH);
    ["/lib", "/lib64", "/usr/lib", "/usr/lib64", "/usr/local/lib"]
        .iter()
        .flat_map(|dir| {
            [
                Path::new(dir).join(name),
                Path::new(dir).join(&triple).join(name),
            ]
        })
        .any(|path| path.exists())
}

/// The running glibc as `(major, minor)`, or `None` off glibc.
pub fn host_glibc() -> Option<(u32, u32)> {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        // SAFETY: glibc returns a static NUL-terminated version string.
        let raw = unsafe { std::ffi::CStr::from_ptr(libc::gnu_get_libc_version()) };
        parse_glibc(raw.to_str().ok()?)
    }
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    {
        None
    }
}

#[cfg_attr(not(all(target_os = "linux", target_env = "gnu")), allow(dead_code))]
fn parse_glibc(text: &str) -> Option<(u32, u32)> {
    let (major, rest) = text.trim().split_once('.')?;
    let minor: String = rest.chars().take_while(char::is_ascii_digit).collect();
    Some((major.parse().ok()?, minor.parse().ok()?))
}

/// Whether the recipe's prebuilt would not run here (glibc too old), so planning falls through
/// to its source build.
pub fn prebuilt_blocked(recipe: &Recipe) -> bool {
    recipe
        .methods
        .iter()
        .any(|method| matches!(method, Method::Cmake(source) if source.prebuilt_unusable()))
}

pub fn is_source_plan(plan: &Plan) -> bool {
    plan.method.starts_with(METHOD_PREFIX)
}

/// Scratch directory beside the install directory.
pub fn work_dir(destination: &Path) -> PathBuf {
    let mut name = destination.file_name().unwrap_or_default().to_os_string();
    name.push(".build");
    destination.with_file_name(name)
}

fn first(env: &Env, names: &[&str]) -> Option<PathBuf> {
    names.iter().find_map(|name| env.find(name))
}

/// Xcode or its Command Line Tools; without them `/usr/bin/cc` is only an installer prompt.
fn apple_developer_tools() -> bool {
    [
        "/Library/Developer/CommandLineTools/usr/bin/clang",
        "/Applications/Xcode.app/Contents/Developer/Toolchains/XcodeDefault.xctoolchain/usr/bin/clang",
    ]
    .iter()
    .any(|path| Path::new(path).exists())
}

fn install_hint() -> &'static str {
    if cfg!(target_os = "macos") {
        "xcode-select --install; CMake from https://cmake.org/download/"
    } else {
        "Debian/Ubuntu: apt install build-essential cmake; Fedora: dnf install gcc-c++ make cmake; Alpine: apk add build-base cmake"
    }
}

/// Plans the build with the CMake and toolchain on `env`'s `PATH` (or `uv` for CMake).
pub fn plan(
    recipe: &Recipe,
    source: &CmakeSource,
    env: &Env,
    destination: &Path,
    uv: Option<PathBuf>,
) -> Result<Plan, Blocked> {
    if cfg!(target_os = "macos") && !apple_developer_tools() {
        return Err(Blocked::Manual(format!(
            "building {} from source needs the Xcode Command Line Tools: run `xcode-select --install`, then run setup again",
            recipe.title
        )));
    }
    let cmake = env.find("cmake");
    let cc = first(env, &["cc", "gcc", "clang"]);
    let cxx = first(env, &["c++", "g++", "clang++"]);
    let make = first(env, &["make", "gmake"]);
    let ninja = env.find("ninja");
    let (Some(runner), Some(cc), Some(cxx), Some(make_program)) = (
        cmake.clone().or(uv.clone()),
        cc.clone(),
        cxx.clone(),
        make.clone().or(ninja.clone()),
    ) else {
        let missing: Vec<&str> = [
            (cmake.is_none() && uv.is_none(), "cmake"),
            (cc.is_none(), "a C compiler (cc)"),
            (cxx.is_none(), "a C++ compiler (c++)"),
            (make.is_none() && ninja.is_none(), "make"),
        ]
        .into_iter()
        .filter_map(|(gone, name)| gone.then_some(name))
        .collect();
        let libs = source.missing_libs();
        let prebuilt = if source.prebuilt_unusable() && !libs.is_empty() {
            format!(
                "; or install {} with your package manager so the prebuilt can run",
                libs.join(", ")
            )
        } else {
            String::new()
        };
        return Err(Blocked::Manual(format!(
            "building {} from source needs {} on PATH; install them ({}), then run setup again{prebuilt}",
            recipe.title,
            missing.join(", "),
            install_hint()
        )));
    };
    let text = |path: &Path| path.display().to_string();
    let prefix_args: Vec<String> = if cmake.is_some() {
        Vec::new()
    } else {
        [
            "tool",
            "run",
            "--no-config",
            "--from",
            CMAKE_REQUIREMENT,
            "cmake",
        ]
        .map(String::from)
        .into()
    };
    let path_var = std::env::join_paths(&env.path)
        .map(|joined| joined.to_string_lossy().into_owned())
        .unwrap_or_default();
    let step = |args: Vec<String>| Step {
        program: text(&runner),
        args: prefix_args.iter().cloned().chain(args).collect(),
        env: vec![("PATH".into(), path_var.clone())],
    };
    let work = work_dir(destination);
    let (src, build, prefix) = (work.join("src"), work.join("build"), work.join("prefix"));
    let fetch = |archive: &Archive, dest: PathBuf| Fetch {
        asset: Asset {
            platform: "source",
            url: archive.url,
            sha256: archive.sha256,
            format: Format::TarGz,
        },
        dest,
        also: Vec::new(),
    };
    let mut fetches = fetch(&source.source, src.clone());
    let mut configure = vec![
        "-S".into(),
        text(&src),
        "-B".into(),
        text(&build),
        "-G".into(),
        if make.is_some() {
            "Unix Makefiles"
        } else {
            "Ninja"
        }
        .into(),
        format!("-DCMAKE_MAKE_PROGRAM={}", text(&make_program)),
        format!("-DCMAKE_C_COMPILER={}", text(&cc)),
        format!("-DCMAKE_CXX_COMPILER={}", text(&cxx)),
        // Compiler launchers (ccache, sccache) found at configure time may be missing at build
        // time; the build runs without them.
        "-DCMAKE_C_COMPILER_LAUNCHER=".into(),
        "-DCMAKE_CXX_COMPILER_LAUNCHER=".into(),
        "-DCMAKE_BUILD_TYPE=Release".into(),
        "-DBUILD_SHARED_LIBS=OFF".into(),
        format!("-DCMAKE_INSTALL_PREFIX={}", text(destination)),
        "-DFETCHCONTENT_FULLY_DISCONNECTED=ON".into(),
    ];
    for (name, archive) in source.deps {
        let dir = work.join("deps").join(name);
        configure.push(format!(
            "-DFETCHCONTENT_SOURCE_DIR_{}={}",
            name.to_ascii_uppercase(),
            text(&dir)
        ));
        fetches.also.push(fetch(archive, dir));
    }
    configure.extend(source.args.iter().map(|arg| (*arg).to_owned()));
    let jobs = std::thread::available_parallelism().map_or(2, usize::from);
    let release = |verb: &str, extra: [String; 2]| {
        let mut args = vec![
            verb.to_owned(),
            text(&build),
            "--config".into(),
            "Release".into(),
        ];
        args.extend(extra);
        step(args)
    };
    Ok(Plan {
        id: recipe.id,
        method: format!(
            "{METHOD_PREFIX}: {} {} with {} and the system compilers, staged in {} and then swapped into {} (sha256-checked source; the previous install is kept until the swap)",
            recipe.title,
            source.version,
            if cmake.is_some() {
                "CMake".to_owned()
            } else {
                format!("CMake ({CMAKE_REQUIREMENT} via uv)")
            },
            work.display(),
            destination.display()
        ),
        destination: destination.to_path_buf(),
        fetch: Some(fetches),
        steps: vec![
            step(configure),
            release("--build", ["--parallel".into(), jobs.to_string()]),
            release("--install", ["--prefix".into(), text(&prefix)]),
        ],
        expected: destination.join(source.binary),
    })
}

/// Runs a source plan: fresh scratch directory, verified fetches, build steps, then a swap that
/// keeps the previous install until the new one is in place. The scratch directory is removed
/// whether or not the build succeeds.
pub fn run(plan: &Plan, cancel: &AtomicBool, progress: &mut dyn FnMut(&str)) -> Result<()> {
    let dest = &plan.destination;
    let work = work_dir(dest);
    ensure!(
        dest.is_absolute() && work.parent() == dest.parent(),
        "source builds need an absolute install directory"
    );
    remove_scratch(&work)?;
    let result = (|| {
        if let Some(fetch) = &plan.fetch {
            for fetch in std::iter::once(fetch).chain(&fetch.also) {
                ensure!(
                    fetch.dest.starts_with(&work),
                    "source archive outside the build directory"
                );
                super::prebuilt::fetch(&fetch.asset, &fetch.dest, cancel, progress)?;
            }
        }
        for step in &plan.steps {
            super::run::run_step(step, cancel, progress)?;
        }
        let staged = work.join("prefix");
        let binary = plan
            .expected
            .strip_prefix(dest)
            .context("source build program is outside its install directory")?;
        ensure!(
            crate::platform::fs::is_executable(&staged.join(binary)),
            "the build finished but did not install {}",
            binary.display()
        );
        progress(&format!("installing the build into {}", dest.display()));
        swap(&staged, dest, &work.join("previous"))
    })();
    let cleanup = remove_scratch(&work);
    result?;
    cleanup
}

/// Removes the scratch directory; a symlink there is refused rather than followed.
fn remove_scratch(work: &Path) -> Result<()> {
    match fs::symlink_metadata(work) {
        Ok(meta) if meta.file_type().is_symlink() => {
            bail!("refusing to use {}: it is a symlink", work.display())
        }
        Ok(_) => fs::remove_dir_all(work).with_context(|| format!("removing {}", work.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error).with_context(|| format!("checking {}", work.display())),
    }
}

/// Moves `staged` to `dest`, parking any previous `dest` at `previous` and putting it back if the
/// move fails.
fn swap(staged: &Path, dest: &Path, previous: &Path) -> Result<()> {
    let had_previous = fs::symlink_metadata(dest).is_ok();
    if had_previous {
        fs::rename(dest, previous).context("setting the previous install aside")?;
    }
    if let Err(error) = fs::rename(staged, dest) {
        if had_previous {
            fs::rename(previous, dest).with_context(|| {
                format!("installing the build failed ({error}) and the previous install could not be restored")
            })?;
        }
        return Err(error).context("installing the build (the previous install was kept)");
    }
    Ok(())
}

/// whisper.cpp 1.9.5 (tag commit d1be6fd, the same build as [`super::prebuilt::WHISPER_CPP`]):
/// whisper.cpp 1.9.5 (tag commit d1be6fd, the same build as [`super::prebuilt::WHISPER_CPP`]):
/// a static `whisper-cli` for macOS without Homebrew, musl Linux, and glibc hosts older than
/// 2.34 or without the OpenMP runtime the prebuilt loads. OpenMP is off here so the binary needs
/// no compiler runtime; ggml uses its own thread pool. ccache detection is off because a launcher
/// found while configuring may not be on the build's `PATH`.
pub const WHISPER_CPP: CmakeSource = CmakeSource {
    version: "1.9.5",
    source: Archive {
        url: "https://github.com/ggml-org/whisper.cpp/archive/refs/tags/v1.9.5.tar.gz",
        sha256: "ff1a9053feb509ff9d7729703355541ae9690073a6b1c40eb692c962e0dc1720",
    },
    deps: &[],
    args: &[
        "-DWHISPER_BUILD_TESTS=OFF",
        "-DWHISPER_BUILD_SERVER=OFF",
        "-DWHISPER_BUILD_EXAMPLES=ON",
        "-DWHISPER_SDL2=OFF",
        "-DWHISPER_CURL=OFF",
        "-DGGML_OPENMP=OFF",
        "-DGGML_CCACHE=OFF",
    ],
    binary: "bin/whisper-cli",
    platforms: &[
        "darwin-arm64",
        "darwin-x64",
        "linux-x64-musl",
        "linux-arm64-musl",
    ],
    prebuilt_min_glibc: Some((2, 34)),
    prebuilt_libs: &["libgomp.so.1", "libstdc++.so.6"],
};

#[cfg(test)]
mod tests;
