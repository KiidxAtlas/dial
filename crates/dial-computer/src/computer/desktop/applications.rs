//! Installed application discovery does not require capture or input
//! permission.

#[cfg(any(dial_desktop_macos, dial_desktop_windows, dial_desktop_linux))]
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::error::{CoreResult, DesktopError};

#[cfg(dial_desktop_linux)]
#[path = "linux/applications.rs"]
mod platform;
#[cfg(dial_desktop_macos)]
#[path = "macos/applications.rs"]
mod platform;
#[cfg(dial_desktop_windows)]
#[path = "win32/applications.rs"]
mod platform;

/// Installed application identity with currently observable process
/// information.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Application {
    pub id: String,
    pub name: String,
    pub path: String,
    pub running: bool,
    pub pid: Option<u32>,
}

/// Filters the native application inventory without requiring screen access.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplicationQuery {
    pub query: Option<String>,
    pub running_only: Option<bool>,
}

/// Controls whether launching an application deliberately activates it.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplicationOpenOptions {
    pub activate: Option<bool>,
}

pub(crate) const fn supported() -> bool {
    cfg!(any(
        dial_desktop_macos,
        dial_desktop_windows,
        dial_desktop_linux
    ))
}

#[cfg(not(any(dial_desktop_macos, dial_desktop_windows, dial_desktop_linux)))]
pub(crate) fn list(_options: ApplicationQuery) -> CoreResult<Vec<Application>> {
    Err(DesktopError::native_unavailable(
        "installed application discovery",
    ))
}

#[cfg(any(dial_desktop_macos, dial_desktop_windows, dial_desktop_linux))]
pub(crate) fn list(options: ApplicationQuery) -> CoreResult<Vec<Application>> {
    let mut apps = platform::list()?;
    let query = options.query.as_deref().unwrap_or_default().to_lowercase();
    apps.retain(|app| {
        (!options.running_only.unwrap_or(false) || app.running)
            && (query.is_empty()
                || app.name.to_lowercase().contains(&query)
                || app.id.to_lowercase().contains(&query)
                || app.path.to_lowercase().contains(&query))
    });
    apps.sort_by(|a, b| {
        a.name
            .cmp(&b.name)
            .then(a.id.cmp(&b.id))
            .then(a.path.cmp(&b.path))
    });
    Ok(apps)
}

/// Resolve identity before display name; ambiguity never launches an arbitrary
/// app.
#[cfg(any(dial_desktop_macos, dial_desktop_windows, dial_desktop_linux, test))]
fn resolve<'a>(apps: &'a [Application], input: &str) -> CoreResult<Option<&'a Application>> {
    let mut exact = apps
        .iter()
        .filter(|app| app.id == input || app.path == input);
    if let Some(first) = exact.next() {
        return unique(first, exact.next(), input).map(Some);
    }
    let folded = input.to_lowercase();
    let mut names = apps.iter().filter(|app| app.name.to_lowercase() == folded);
    names
        .next()
        .map(|first| unique(first, names.next(), input))
        .transpose()
}

#[cfg(any(dial_desktop_macos, dial_desktop_windows, dial_desktop_linux, test))]
fn unique<'a>(
    first: &'a Application,
    second: Option<&Application>,
    input: &str,
) -> CoreResult<&'a Application> {
    if let Some(second) = second {
        return Err(DesktopError::invalid_target(format!(
            "application {input:?} is ambiguous; use an exact native path (matches include {:?} and \
			 {:?})",
            first.path, second.path,
        )));
    }
    Ok(first)
}

pub(crate) fn open(input: &str, options: ApplicationOpenOptions) -> CoreResult<Application> {
    if input.is_empty() || input.contains('\0') {
        return Err(DesktopError::invalid_target(
            "application identity must be nonempty and contain no NUL",
        ));
    }
    #[cfg(any(dial_desktop_macos, dial_desktop_windows, dial_desktop_linux))]
    {
        let apps = platform::list()?;
        // Native paths are checked before display names so a real package path is
        // never mistaken for a similarly named installed application.
        let app = if apps.iter().any(|app| app.id == input || app.path == input) {
            resolve(&apps, input)?
                .cloned()
                .ok_or_else(|| DesktopError::invalid_target("application disappeared"))?
        } else if Path::new(input).is_absolute() || input.contains(std::path::MAIN_SEPARATOR) {
            platform::from_path(Path::new(input))?
        } else if let Some(app) = resolve(&apps, input)?.cloned() {
            app
        } else if Path::new(input).exists() {
            platform::from_path(Path::new(input))?
        } else {
            return Err(DesktopError::invalid_target(format!(
                "application {input:?} was not found; use apps.list() or an existing native \
				 application path"
            )));
        };
        platform::open(app, options.activate.unwrap_or(false))
    }
    #[cfg(not(any(dial_desktop_macos, dial_desktop_windows, dial_desktop_linux)))]
    {
        let _ = options;
        Err(DesktopError::native_unavailable(
            "native application launch",
        ))
    }
}

/// Gracefully quits (or force-terminates when `force` is true) a running
/// application identified by its bundle/app id, display name, path, or numeric PID.
/// Returns `Ok(true)` if a quit signal was delivered and `Ok(false)` if not running.
pub(crate) fn quit(input: &str, force: bool) -> CoreResult<bool> {
    if input.is_empty() || input.contains('\0') {
        return Err(DesktopError::invalid_target(
            "application identity must be nonempty and contain no NUL",
        ));
    }
    #[cfg(any(dial_desktop_macos, dial_desktop_windows, dial_desktop_linux))]
    {
        let pid = if let Ok(numeric_pid) = input.trim().parse::<u32>()
            && numeric_pid > 0
        {
            Some(numeric_pid)
        } else {
            let apps = platform::list()?;
            let app = resolve(&apps, input)?.ok_or_else(|| {
                DesktopError::invalid_target(format!(
                    "application {input:?} was not found; use apps.list() or a numeric PID"
                ))
            })?;
            app.pid
        };
        let Some(pid) = pid else {
            return Ok(false);
        };
        quit_pid(pid, force)
    }
    #[cfg(not(any(dial_desktop_macos, dial_desktop_windows, dial_desktop_linux)))]
    {
        let _ = force;
        Err(DesktopError::native_unavailable("application quit"))
    }
}

#[cfg(dial_desktop_macos)]
fn quit_pid(pid: u32, force: bool) -> CoreResult<bool> {
    use objc2_app_kit::NSRunningApplication;
    let pid = i32::try_from(pid)
        .map_err(|_| DesktopError::invalid_target("invalid process id for quit"))?;
    let Some(app) = NSRunningApplication::runningApplicationWithProcessIdentifier(pid) else {
        return Ok(false);
    };
    if app.isTerminated() {
        return Ok(false);
    }
    let ok = if force {
        app.forceTerminate()
    } else {
        app.terminate()
    };
    if !ok {
        return Err(DesktopError::input_failed(format!(
            "macOS rejected {} request for pid {pid}",
            if force { "forceTerminate" } else { "terminate" }
        )));
    }
    Ok(true)
}

#[cfg(dial_desktop_windows)]
fn quit_pid(pid: u32, force: bool) -> CoreResult<bool> {
    use std::process::{Command, Stdio};
    let mut cmd = Command::new("taskkill");
    cmd.args(["/PID", &pid.to_string()]);
    if force {
        cmd.arg("/F");
    }
    let status = crate::platform::process::spawn(
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    )
    .map_err(|e| DesktopError::internal(format!("failed to run taskkill: {e}")))?
    .wait()
    .map_err(|e| DesktopError::internal(format!("taskkill failed: {e}")))?;
    Ok(status.success())
}

#[cfg(dial_desktop_linux)]
fn quit_pid(pid: u32, force: bool) -> CoreResult<bool> {
    let pid = libc::pid_t::try_from(pid)
        .map_err(|_| DesktopError::invalid_target("invalid process id for quit"))?;
    let signal = if force { libc::SIGKILL } else { libc::SIGTERM };
    // SAFETY: `kill` sends a POSIX signal to the specified PID.
    let rc = unsafe { libc::kill(pid, signal) };
    if rc == 0 {
        Ok(true)
    } else {
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() == Some(libc::ESRCH) {
            Ok(false)
        } else {
            Err(DesktopError::input_failed(format!(
                "failed to signal pid {pid}: {err}"
            )))
        }
    }
}

/// Validates and opens an `http://`, `https://`, or `mailto:` URL in the OS default handler.
pub(crate) fn open_url(url: &str) -> CoreResult<()> {
    let trimmed = url.trim();
    validate_open_url(trimmed)?;
    open_with_os_handler(trimmed)
}

pub(crate) fn validate_open_url(url: &str) -> CoreResult<()> {
    if url.is_empty() || url.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return Err(DesktopError::invalid_target(
            "URL must be nonempty and contain no control characters",
        ));
    }
    let lower = url.to_ascii_lowercase();
    if !(lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("mailto:"))
    {
        return Err(DesktopError::invalid_target(
            "openUrl only supports http://, https://, and mailto: URLs",
        ));
    }
    Ok(())
}

/// Opens an existing local file or directory path in the OS default application.
pub(crate) fn open_path(path: &str) -> CoreResult<()> {
    if path.is_empty() || path.contains('\0') {
        return Err(DesktopError::invalid_target(
            "path must be nonempty and contain no NUL",
        ));
    }
    if !std::path::Path::new(path).exists() {
        return Err(DesktopError::invalid_target(format!(
            "path {path:?} does not exist"
        )));
    }
    open_with_os_handler(path)
}

fn open_with_os_handler(target: &str) -> CoreResult<()> {
    #[cfg(any(target_os = "macos", target_os = "linux", windows))]
    {
        use std::process::{Command, Stdio};
        #[cfg(target_os = "macos")]
        let (program, args): (&str, Vec<&str>) = ("open", vec![target]);
        #[cfg(target_os = "linux")]
        let (program, args): (&str, Vec<&str>) = ("xdg-open", vec![target]);
        #[cfg(windows)]
        let (program, args): (&str, Vec<&str>) = if target.to_ascii_lowercase().starts_with("http")
            || target.to_ascii_lowercase().starts_with("mailto:")
        {
            ("rundll32.exe", vec!["url.dll,FileProtocolHandler", target])
        } else {
            ("explorer.exe", vec![target])
        };
        let status = crate::platform::process::spawn(
            Command::new(program)
                .args(&args)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null()),
        )
        .map_err(|e| DesktopError::internal(format!("failed to invoke {program}: {e}")))?
        .wait()
        .map_err(|e| DesktopError::internal(format!("{program} failed: {e}")))?;
        if !status.success() {
            return Err(DesktopError::internal(format!(
                "{program} exited with {status} for {target:?}"
            )));
        }
        Ok(())
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    {
        let _ = target;
        Err(DesktopError::native_unavailable("openUrl / openPath"))
    }
}

#[cfg(test)]
mod tests;
