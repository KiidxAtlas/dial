//! A machine-wide limit on heavy builds, shared by every Dial session of this user.
//!
//! Each slot is a lock file. The OS drops the lock when its owner exits, so a crashed session
//! never leaves a slot taken. The limit only orders work: a build that has queued for
//! [`MAX_QUEUE`] starts anyway, and any failure to use the lock files admits the build.
use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Longest time a build queues for a slot before it starts regardless.
pub(super) const MAX_QUEUE: Duration = Duration::from_secs(600);
/// Longest time one command keeps a slot, so a build followed by a server cannot hold it for good.
pub(super) const MAX_HOLD: Duration = Duration::from_secs(1200);
/// A command whose compilers are visible gives its slot back after this long without one, which
/// is when its tests or the built program run.
pub(super) const COMPILER_GONE: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 30 });
/// Time between looks at the processes of a command that holds a slot.
pub(super) const SAMPLE_EVERY: Duration =
    Duration::from_millis(if cfg!(test) { 100 } else { 5000 });

const CPUS_PER_BUILD: usize = 6;
const MEMORY_PER_BUILD: u64 = 12 << 30;
const MAX_AUTOMATIC: usize = 8;

/// How to tell that a build command has finished compiling.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::tools::exec) enum Build {
    /// It starts compiler processes that [`is_compiler`] knows.
    Visible,
    /// It compiles inside its own process or a daemon, so only its exit tells.
    Opaque,
}

/// The kind of heavy build `script` runs, if any.
pub(in crate::tools::exec) fn classify(script: &str) -> Option<Build> {
    let mut found = None;
    for words in crate::tools::exec::git_guard::invocations(script) {
        match classify_one(&words) {
            Some(Build::Visible) => return Some(Build::Visible),
            other => found = found.or(other),
        }
    }
    found
}

fn classify_one(words: &[String]) -> Option<Build> {
    let (program, args) = words.split_first()?;
    let program = program.rsplit(['/', '\\']).next()?;
    let program = [".exe", ".cmd", ".bat"]
        .iter()
        .find_map(|suffix| program.strip_suffix(suffix))
        .unwrap_or(program);
    if args.iter().any(|arg| {
        matches!(
            arg.as_str(),
            "--help" | "-h" | "--version" | "--dry-run" | "--watch"
        )
    }) {
        return None;
    }
    let verb = args
        .iter()
        .map(String::as_str)
        .find(|arg| !arg.starts_with(['-', '+']))
        .unwrap_or("");
    let has = |name: &str| args.iter().any(|arg| arg == name);
    let (build, kind) = match program {
        "cargo" => (
            matches!(
                verb,
                "build"
                    | "b"
                    | "check"
                    | "c"
                    | "clippy"
                    | "doc"
                    | "rustc"
                    | "test"
                    | "t"
                    | "bench"
                    | "nextest"
                    | "install"
                    | "run"
                    | "r"
            ),
            Build::Visible,
        ),
        "make" | "gmake" | "ninja" | "xcodebuild" => (!has("-n"), Build::Visible),
        "cmake" => (has("--build"), Build::Visible),
        "go" => (
            matches!(verb, "build" | "test" | "install" | "vet"),
            Build::Visible,
        ),
        "swift" => (matches!(verb, "build" | "test"), Build::Visible),
        "gradle" | "gradlew" | "mvn" | "mvnw" => (!verb.is_empty(), Build::Opaque),
        "bazel" | "bazelisk" | "dotnet" => {
            (matches!(verb, "build" | "test" | "publish"), Build::Opaque)
        }
        "npm" | "pnpm" | "yarn" | "bun" => (
            has("build") || args.iter().any(|arg| arg.starts_with("build:")),
            Build::Opaque,
        ),
        "tsc" | "vue-tsc" => (!has("-w"), Build::Opaque),
        _ => return None,
    };
    build.then_some(kind)
}

/// Whether a process of this name compiles or links. macOS and Linux cut names to 15 bytes.
pub(super) fn is_compiler(name: &str) -> bool {
    let name = name.strip_suffix(".exe").unwrap_or(name);
    matches!(
        name,
        "rustc"
            | "rustdoc"
            | "clippy-driver"
            | "sccache"
            | "cc"
            | "c++"
            | "gcc"
            | "g++"
            | "cc1"
            | "cc1plus"
            | "collect2"
            | "as"
            | "cl"
            | "link"
            | "ld"
            | "lld"
            | "ld.lld"
            | "rust-lld"
            | "mold"
            | "compile"
            | "swiftc"
            | "swift-frontend"
            | "dsymutil"
    ) || name.starts_with("clang")
}

/// Builds that can run at once on a machine of this size without starving each other.
fn automatic_limit(cpus: usize, memory: Option<u64>) -> usize {
    let by_memory = memory.map_or(usize::MAX, |bytes| {
        usize::try_from(bytes / MEMORY_PER_BUILD).unwrap_or(usize::MAX)
    });
    (cpus / CPUS_PER_BUILD)
        .min(by_memory)
        .clamp(1, MAX_AUTOMATIC)
}

#[derive(Debug)]
pub(crate) struct Slots {
    dir: PathBuf,
    limit: usize,
}

/// A held slot; dropping it frees the slot.
#[derive(Debug)]
pub(super) struct Slot {
    _lock: File,
}

impl Slots {
    /// Slots kept in `dir`. A `limit` of zero sizes the limit to this machine.
    pub(crate) fn new(dir: &Path, limit: usize) -> Self {
        let limit = if limit > 0 {
            limit
        } else {
            automatic_limit(
                std::thread::available_parallelism().map_or(1, usize::from),
                crate::llm::local_fit::physical_memory_bytes(),
            )
        };
        Self {
            dir: dir.to_owned(),
            limit,
        }
    }

    pub(super) fn limit(&self) -> usize {
        self.limit
    }

    /// A free slot, `Ok(None)` when all are taken, or an error when the lock files are unusable.
    pub(super) fn try_take(&self) -> anyhow::Result<Option<Slot>> {
        for index in 0..self.limit {
            let lock =
                crate::platform::lock::open_lock(&self.dir.join(format!("slot-{index}.lock")))?;
            match lock.try_lock().map_err(std::io::Error::from) {
                Ok(()) => return Ok(Some(Slot { _lock: lock })),
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(error) => return Err(error.into()),
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests;
