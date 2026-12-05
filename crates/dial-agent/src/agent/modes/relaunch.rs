//! `/restart` relaunch planning. The process is replaced with the same launch flags, resuming the
//! current session when it is persisted on disk. The exec itself must run after the terminal has
//! been restored, so the caller (app exit hook) invokes [`exec`] once the TUI is gone.
use std::ffi::OsString;

/// Flags that select a session at launch. They are dropped so the planned `--resume` is the only
/// selector (`-c` / `--continue` conflict with `--resume`).
const SESSION_FLAGS: &[&str] = &["-c", "--continue", "-r", "--resume", "-s", "--session"];

/// One-shot launch flag. The relaunch drops it so it cannot restart the original goal.
const ONE_SHOT_VALUE_FLAG: &str = "--goal";

/// Argv (excluding the program name) for the relaunched process.
///
/// `launch` is the original argv minus the program name. `resume_id` is the current session id,
/// passed only when its session file exists on disk (an unsaved session has nothing to resume).
pub fn relaunch_args(launch: &[OsString], resume_id: Option<&str>) -> Vec<OsString> {
    let mut out = Vec::with_capacity(launch.len() + 2);
    let mut skip_value = false;
    let mut skip_one_shot_value = false;
    for arg in launch {
        if skip_one_shot_value {
            skip_one_shot_value = false;
            continue;
        }
        if skip_value {
            // A bare `--resume <id>` or `-r <id>` consumed the next token only when it is a value,
            // so a following flag ends the skip.
            skip_value = arg.to_str().is_some_and(|s| !s.starts_with('-'));
            if skip_value {
                skip_value = false;
                continue;
            }
        }
        let text = arg.to_string_lossy();
        // `-rVALUE` carries its value inline (clap short-flag form); the planned `--resume` replaces it.
        if text.len() > 2 && text.starts_with("-r") {
            continue;
        }
        if let Some((flag, _)) = text.split_once('=')
            && SESSION_FLAGS.contains(&flag)
        {
            continue;
        }
        if SESSION_FLAGS.contains(&text.as_ref()) {
            // `--resume`, `-r` and `--session` take an optional value; `-c` / `--continue` take none.
            skip_value = !matches!(text.as_ref(), "-c" | "--continue");
            continue;
        }
        if let Some((ONE_SHOT_VALUE_FLAG, _)) = text.split_once('=') {
            continue;
        }
        if text == ONE_SHOT_VALUE_FLAG {
            skip_one_shot_value = true;
            continue;
        }
        out.push(arg.clone());
    }
    if let Some(id) = resume_id {
        out.push("--resume".into());
        out.push(id.into());
    }
    out
}

/// Removes the positional prompt from `launch`. `prompt` is the words joined with single spaces
/// (`cli.prompt.join(" ")`), so the first contiguous run of argv tokens (from the end) that joins to it
/// is the prompt. The resumed session must not receive the prompt again.
pub fn without_prompt(launch: &[OsString], prompt: &str) -> Vec<OsString> {
    if prompt.is_empty() {
        return launch.to_vec();
    }
    let words: Vec<String> = launch
        .iter()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    for start in (0..words.len()).rev() {
        let mut joined = String::new();
        for end in start..words.len() {
            if end > start {
                joined.push(' ');
            }
            joined.push_str(&words[end]);
            if joined == prompt {
                return launch[..start]
                    .iter()
                    .chain(&launch[end + 1..])
                    .cloned()
                    .collect();
            }
            if joined.len() >= prompt.len() {
                break;
            }
        }
    }
    launch.to_vec()
}

/// Replace the current process with `dial` relaunched with `args`. Returns only on failure.
#[cfg(unix)]
pub fn exec(args: &[OsString]) -> std::io::Error {
    use std::os::unix::process::CommandExt;
    let program = match std::env::current_exe() {
        Ok(path) => path,
        Err(err) => return err,
    };
    std::process::Command::new(program).args(args).exec()
}

#[cfg(test)]
mod tests;
