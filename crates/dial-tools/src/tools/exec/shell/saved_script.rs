//! Keeps a long inline heredoc script as a file, so a small fix does not need the whole script again.
//!
//! Only a command that is exactly one interpreter reading one quoted heredoc qualifies: nothing in
//! it is expanded by the shell, so feeding the saved body to the same interpreter on standard input
//! is the same program.
use crate::tools::Workspace;
use crate::workspace_copy::SCRATCH_DIR;
use sha2::{Digest, Sha256};
use std::{fs, io::Write, path::Path};

/// Shorter scripts cost about as much to repeat as to name.
const MIN_BYTES: usize = 1000;
const MAX_BYTES: usize = 64 * 1024;
/// Scripts kept per workspace; the oldest are removed first.
const MAX_FILES: usize = 32;
const DIRECTORY: &str = "scripts";

#[derive(Debug, PartialEq, Eq)]
pub struct SavedScript {
    /// Workspace-relative path.
    pub path: String,
    /// Command that runs the saved file the way the original command ran it.
    pub rerun: String,
}

struct Heredoc<'a> {
    launch: &'a str,
    body: &'a str,
    extension: &'static str,
}

fn heredoc(command: &str) -> Option<Heredoc<'_>> {
    // Only allow Python flags that preserve stdin as the program (not -c, -m or a filename).
    static HEAD: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(
            r#"^((?:cd [A-Za-z0-9_./-]+ && )?(python3?(?:[ \t]+-[Bu])*|node|ruby|perl|bash|sh)(?:[ \t]+-)?)[ \t]*<<[ \t]*(?:'([A-Za-z0-9_]+)'|"([A-Za-z0-9_]+)")$"#,
        )
        .expect("valid heredoc pattern")
    });
    let (head, rest) = command.trim().split_once('\n')?;
    let head = HEAD.captures(head.trim_end())?;
    let end = head.get(3).or_else(|| head.get(4))?.as_str();
    let body = rest.strip_suffix(end)?;
    // The first line equal to the delimiter ends the heredoc; anything after it is more shell.
    if body.len() > MAX_BYTES
        || !body.ends_with('\n')
        || body.lines().any(|line| line == end)
        || matches!(
            crate::storage::redact::redact_text(body),
            std::borrow::Cow::Owned(_)
        )
    {
        return None;
    }
    Some(Heredoc {
        launch: head.get(1)?.as_str(),
        body,
        extension: match head.get(2)?.as_str() {
            "node" => "js",
            "ruby" => "rb",
            "perl" => "pl",
            "bash" | "sh" => "sh",
            _ => "py",
        },
    })
}

/// Diagnostics can inspect short Python scripts too, but must not expose recognized credentials.
pub(super) fn python_body(command: &str) -> Option<&str> {
    heredoc(command)
        .filter(|script| script.extension == "py")
        .map(|script| script.body)
}

fn real_directory(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_dir())
}

/// Save the script in `command` and return how to rerun it. `None` when the command has another
/// shape, holds a recognized credential, or was already saved (an edited copy is never replaced).
pub fn save(ws: &Workspace, command: &str, has_cwd: bool) -> Option<SavedScript> {
    let script = heredoc(command)?;
    if script.body.len() < MIN_BYTES {
        return None;
    }
    let scratch = ws.root().join(SCRATCH_DIR);
    let directory = scratch.join(DIRECTORY);
    if !real_directory(&scratch) {
        return None;
    }
    if fs::symlink_metadata(&directory).is_err() {
        fs::create_dir(&directory).ok()?;
    }
    if !real_directory(&directory) {
        return None;
    }
    let digest = crate::hex(&Sha256::digest(script.body.as_bytes()));
    let name = format!("{}.{}", &digest[..12], script.extension);
    let path = format!("{SCRATCH_DIR}/{DIRECTORY}/{name}");
    let target = if has_cwd || script.launch.starts_with("cd ") {
        // Windows roots are not portable shell words.
        if cfg!(windows) {
            return None;
        }
        super::super::kernel::shell_quote(directory.join(&name).to_str()?)
    } else {
        path.clone()
    };
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(directory.join(&name)).ok()?;
    if file.write_all(script.body.as_bytes()).is_err() {
        drop(file);
        let _ = fs::remove_file(directory.join(&name));
        return None;
    }
    prune(&directory, &name);
    Some(SavedScript {
        path,
        rerun: format!("{} < {target}", script.launch),
    })
}

fn prune(directory: &Path, keep: &str) {
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    let mut saved: Vec<_> = entries
        .flatten()
        .filter(|entry| {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            name != keep
                && name.split_once('.').is_some_and(|(stem, _)| {
                    stem.len() == 12 && stem.bytes().all(|byte| byte.is_ascii_hexdigit())
                })
        })
        .filter_map(|entry| {
            let metadata = entry.metadata().ok().filter(fs::Metadata::is_file)?;
            Some((metadata.modified().ok()?, entry.path()))
        })
        .collect();
    saved.sort();
    let excess = (saved.len() + 1).saturating_sub(MAX_FILES);
    for (_, path) in saved.into_iter().take(excess) {
        let _ = fs::remove_file(path);
    }
}

#[cfg(test)]
mod tests;
