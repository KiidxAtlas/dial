//! Built-in POSIX shell for the `bash` tool (`shell.backend = "embedded"`).
//!
//! The shell runs in a child process: the Dial binary re-executed with [`HOST_ARG`] and the path
//! of a one-shot script file. That keeps pipes, redirects, process groups, timeouts, and the OS
//! sandbox identical to running `/bin/bash`. The shell language and POSIX builtins (`cd`, `echo`,
//! `printf`, `test`, `read`, `export`, ...) come from brush; the common coreutils are in
//! [`builtins`] and are resolved before `PATH`.

#[cfg(feature = "embedded-shell")]
pub mod builtins;
pub mod state;

#[cfg(any(test, feature = "embedded-shell"))]
use std::fs;
use std::fs::OpenOptions;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// argv[1] that makes the Dial binary act as the embedded shell host.
pub const HOST_ARG: &str = "__embedded-shell";
/// Test hook: overrides the executable used as the embedded shell host.
pub const HOST_EXE_ENV: &str = "DIAL_EMBEDDED_SHELL_HOST";
/// File-name prefix of script files handed to the host; the host only removes files with it.
const SCRIPT_PREFIX: &str = "dial-shell-";

/// Executable that hosts the embedded shell: `DIAL_EMBEDDED_SHELL_HOST` if set, else this binary.
pub fn host_exe() -> io::Result<PathBuf> {
    match std::env::var_os(HOST_EXE_ENV) {
        Some(path) => Ok(PathBuf::from(path)),
        None => {
            let exe = std::env::current_exe()?;
            if is_test_binary(&exe) {
                return Err(io::Error::other(format!(
                    "a test binary cannot host the embedded shell: run `make test-module MOD=<module>` or set {HOST_EXE_ENV} to a built dial binary"
                )));
            }
            Ok(exe)
        }
    }
}

/// Cargo names test harnesses `<name>-<16 hex digits>` and puts them in `deps/`, or in
/// `build/<package>/<same hash>/out/` under its newer build-directory layout.
fn is_test_binary(exe: &Path) -> bool {
    let Some((_, hash)) = exe
        .file_stem()
        .and_then(|stem| stem.to_str())
        .and_then(|stem| stem.rsplit_once('-'))
    else {
        return false;
    };
    hash.len() == 16
        && hash.bytes().all(|b| b.is_ascii_hexdigit())
        && exe
            .parent()
            .is_some_and(|dir| dir.ends_with("deps") || dir.ends_with(Path::new(hash).join("out")))
}

/// Writes `script` to a fresh single-use file in `scratch` and returns the host program and its
/// arguments. The host deletes the file after reading it.
pub fn invocation(scratch: &Path, script: &str) -> io::Result<(PathBuf, Vec<String>)> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let path = scratch.join(format!(
        "{SCRIPT_PREFIX}{}-{nanos}-{n}.sh",
        std::process::id()
    ));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)?;
    file.write_all(script.as_bytes())?;
    file.flush()?;
    Ok((
        host_exe()?,
        vec![HOST_ARG.to_owned(), path.display().to_string()],
    ))
}

/// Removes the script file an [`invocation`] wrote, given the host command line (`HOST_ARG <path>`
/// somewhere in it, possibly wrapped by a sandbox launcher). Callers use it when the host will
/// never run (command construction or spawn failed), because only the host deletes the file.
/// Only files carrying [`SCRIPT_PREFIX`] are touched.
pub fn discard_script<S: AsRef<std::ffi::OsStr>>(args: impl IntoIterator<Item = S>) {
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        if arg.as_ref() != HOST_ARG {
            continue;
        }
        if let Some(path) = args.next() {
            let path = Path::new(path.as_ref());
            if path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with(SCRIPT_PREFIX))
            {
                let _ = std::fs::remove_file(path);
            }
        }
        return;
    }
}

/// Runs a script file as the embedded shell host and returns the process exit code.
#[cfg(feature = "embedded-shell")]
pub fn run_host(script_path: &Path) -> i32 {
    run_host_with_state(script_path, None)
}

/// Watch the direct parent (the separate owner for durable jobs). Checking
/// reparenting avoids signalling a recycled PID or relying on a live controller.
#[cfg(all(unix, feature = "embedded-shell"))]
fn watch_owner() -> io::Result<std::sync::mpsc::Sender<()>> {
    use crate::platform::process::{is_group_leader, kill_group};
    use std::sync::mpsc;
    use std::time::Duration;

    // SAFETY: getppid takes no pointers and only reads the current parent ID.
    let parent = || unsafe { libc::getppid() };
    let owner = parent();
    // launchd may already have adopted us before main. On Linux PID 1 may
    // instead be a legitimate sandbox init or a containerized controller.
    if cfg!(target_os = "macos") && owner == 1 {
        return Err(io::Error::other("embedded shell owner already exited"));
    }
    let (guard, done) = mpsc::channel();
    // A busy shell or a blocking builtin must not starve the monitor.
    std::thread::Builder::new()
        .name("dial-shell-owner".into())
        .spawn(move || {
            while let Err(mpsc::RecvTimeoutError::Timeout) =
                done.recv_timeout(Duration::from_secs(1))
            {
                if parent() != owner {
                    let pid = std::process::id();
                    if is_group_leader(pid) {
                        let _ = kill_group(pid);
                    }
                    std::process::exit(125);
                }
            }
        })?;
    Ok(guard)
}

#[cfg(feature = "embedded-shell")]
pub fn run_host_with_state(script_path: &Path, state_path: Option<&Path>) -> i32 {
    let managed = script_path
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.starts_with(SCRIPT_PREFIX));
    #[cfg(unix)]
    let _owner = match managed.then(watch_owner).transpose() {
        Ok(guard) => guard,
        Err(error) => {
            eprintln!("dial: watching embedded shell owner: {error}");
            return 125;
        }
    };
    let seed = match state_path.map(state::read).transpose() {
        Ok(seed) => seed,
        Err(error) => {
            eprintln!("dial: {error}");
            return 2;
        }
    };
    use brush_builtins::{BuiltinSet, ShellBuilderExt};
    use brush_core::{ProfileLoadBehavior, RcLoadBehavior, SourceInfo};

    let script = fs::read_to_string(script_path);
    // The script file is single-use and only ever ours; remove it whatever happened.
    if managed {
        let _ = fs::remove_file(script_path);
    }
    let script = match script {
        Ok(script) => script,
        Err(err) => {
            eprintln!(
                "dial: cannot read shell script {}: {err}",
                script_path.display()
            );
            return 2;
        }
    };
    // Multi-threaded on purpose: brush builtins such as `read` block this thread while other
    // pipeline stages still need the I/O and signal driver to reap the programs they started.
    // A current-thread runtime deadlocks there. Two workers keep the per-command cost small.
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        // Pipeline stages run on pool threads; give nested functions there the depth they have on
        // the main thread.
        .thread_stack_size(8 * 1024 * 1024)
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(err) => {
            eprintln!("dial: cannot start the embedded shell runtime: {err}");
            return 2;
        }
    };
    // Only a named session needs a baseline for its export delta.
    let exchange = state_path.map(|path| (path, state::inherited_env()));
    runtime.block_on(async move {
        let mut shell = match brush_core::Shell::builder()
            .default_builtins(BuiltinSet::BashMode)
            .builtins(builtins::registrations())
            .profile(ProfileLoadBehavior::Skip)
            .rc(RcLoadBehavior::Skip)
            .interactive(false)
            .shell_name("bash".to_owned())
            .build()
            .await
        {
            Ok(shell) => shell,
            Err(err) => {
                eprintln!("dial: cannot start the embedded shell: {err}");
                return 2;
            }
        };
        // CoreFoundation may add this process-local bookkeeping entry while the linked Dial
        // executable starts, after the launcher has cleared and allowlisted its environment.
        // It is not part of the portable command environment; keep the scrub boundary intact.
        #[cfg(target_os = "macos")]
        if let Err(error) = shell.env_mut().unset("__CF_USER_TEXT_ENCODING") {
            eprintln!("dial: scrubbing embedded shell environment: {error}");
            return 2;
        }
        if let Some(seed) = &seed {
            for (name, value) in &seed.exported {
                let mut variable = brush_core::variables::ShellVariable::new(value.clone());
                variable.export();
                if let Err(error) = shell.env_mut().set_global(name, variable) {
                    eprintln!("dial: restoring shell state: {error}");
                    return 2;
                }
            }
        }
        let params = shell.default_exec_params();
        let source = SourceInfo::default();
        match shell.run_string(script, &source, &params).await {
            Ok(result) => {
                if let Some((path, inherited)) = exchange {
                    let exported = state::changed_exports(
                        shell.env().iter_exported().filter_map(|(name, variable)| {
                            if let brush_core::variables::ShellValue::String(value) =
                                variable.value()
                            {
                                Some((name.clone(), value.clone()))
                            } else {
                                None
                            }
                        }),
                        &inherited,
                    );
                    let state = state::State {
                        schema_version: 1,
                        completed: true,
                        cwd: shell.working_dir().to_owned(),
                        exported,
                    };
                    if let Err(error) = state.validate().and_then(|()| {
                        crate::config::settings_store::write_private(
                            path,
                            &serde_json::to_vec(&state).map_err(|error| error.to_string())?,
                        )
                        .map_err(|error| error.to_string())
                    }) {
                        eprintln!("dial: saving shell state: {error}");
                        return 125;
                    }
                }
                i32::from(u8::from(result.exit_code))
            }
            Err(err) => {
                eprintln!("dial: {err}");
                2
            }
        }
    })
}

#[cfg(test)]
mod tests;
