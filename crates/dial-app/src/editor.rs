//! The user's `$VISUAL`/`$EDITOR`, shared by the draft editor and `dial config edit`.

use std::process::Command;

/// The editor setting, or `None` when neither variable is set.
pub(crate) fn configured() -> Option<String> {
    ["VISUAL", "EDITOR"]
        .into_iter()
        .filter_map(|name| std::env::var(name).ok())
        .find(|value| !value.trim().is_empty())
        // Windows rarely sets either variable; Notepad ships with every install.
        .or_else(|| cfg!(windows).then(|| "notepad".to_owned()))
}

/// The editor setting may carry arguments (`code --wait`), so it goes through the shell.
#[cfg(unix)]
pub(crate) fn open(
    editor: &str,
    path: &std::path::Path,
) -> std::io::Result<std::process::ExitStatus> {
    Command::new("/bin/sh")
        .arg("-c")
        .arg(format!("{editor} \"$1\""))
        .arg("dial-editor")
        .arg(path)
        .status()
}

/// The editor setting may carry arguments (`code --wait`), so it goes through PowerShell.
/// PowerShell 7 (`pwsh`) is an optional install; Windows PowerShell ships with every Windows.
#[cfg(windows)]
pub(crate) fn open(
    editor: &str,
    path: &std::path::Path,
) -> std::io::Result<std::process::ExitStatus> {
    let invocation = editor_invocation(editor, std::path::Path::new(editor.trim()).is_file());
    let run = |shell: &str| {
        Command::new(shell)
            .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command"])
            .arg(format!("{invocation} $env:DIAL_EDITOR_FILE"))
            .env("DIAL_EDITOR_FILE", path)
            .status()
    };
    match run("pwsh") {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => run("powershell.exe"),
        other => other,
    }
}

/// The PowerShell call operator for `editor`. A setting that names an existing file is one path,
/// often with spaces (`C:\Program Files\Notepad++\notepad++.exe`), so it is single-quoted;
/// anything else is a command line with arguments and is used as written.
#[cfg(any(windows, test))]
fn editor_invocation(editor: &str, is_file: bool) -> String {
    if is_file {
        format!("& '{}'", editor.trim().replace('\'', "''"))
    } else {
        format!("& {editor}")
    }
}

#[cfg(test)]
mod tests;
