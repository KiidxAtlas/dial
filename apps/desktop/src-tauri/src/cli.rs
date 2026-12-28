//! Command-line options.

use std::ffi::OsString;
use std::path::PathBuf;

#[cfg(test)]
mod tests;

pub const USAGE: &str = "\
Usage: dial-desktop [OPTIONS] [WORKSPACE] [-- RPC_ARGS...]
       dial-desktop dial://LINK

Opens the Dial desktop app on WORKSPACE. Without one it uses the current directory when started
from a project in a terminal, else the most recently opened folder, else it asks for a folder.
On Windows, AppData folders are not opened automatically.

Options:
  --dial PATH         Dial engine binary (default: $DIAL_BIN, else the engine chosen in
                      Settings › Updates, else the selected Desktop copy, else `dial` on
                      PATH or in the usual installation folders, else the engine shipped
                      inside the app)
  --preview[=KIND]    Show the design preview without an engine; KIND is `session` (default),
                      `demo` (every kind of chat row), `question` or `empty`
  -h, --help          Show this help

Chats use a private stdio engine.
Arguments after `--` are passed to `dial rpc`, for example `-- --model local`.";

/// Which fixture the design preview shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Preview {
    /// A session mid-turn: every kind of row, an approval and a plan.
    Session,
    /// A fresh session's empty state.
    Empty,
    /// The session waiting on a question from the agent instead of an approval.
    Question,
    /// A catalog of every row, outcome and card, for changing and checking the transcript.
    Demo,
}

/// Parsed options.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Cli {
    pub workspace: Option<PathBuf>,
    pub dial: Option<OsString>,
    pub preview: Option<Preview>,
    pub rpc_args: Vec<OsString>,
    /// The `dial://` link the system started Dial with (Windows and Linux).
    pub link: Option<String>,
    pub help: bool,
}

/// Parse arguments (without the program name).
pub fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Cli, String> {
    let mut cli = Cli::default();
    let mut args = args.into_iter().peekable();
    // The system passes a link as the only argument. More would mean the link broke out of its
    // quotes to add options such as `--dial`, so refuse them all.
    if let Some(link) = args.next_if(|arg| crate::links::is_link(&arg.to_string_lossy())) {
        if args.next().is_some() {
            return Err("a dial:// link cannot be combined with other arguments".into());
        }
        cli.link = Some(link.to_string_lossy().into_owned());
        return Ok(cli);
    }
    while let Some(arg) = args.next() {
        let text = arg.to_string_lossy();
        match text.as_ref() {
            "--" => {
                cli.rpc_args.extend(args.by_ref());
                break;
            }
            "-h" | "--help" => cli.help = true,
            "--preview" | "--preview=session" => cli.preview = Some(Preview::Session),
            "--preview=empty" => cli.preview = Some(Preview::Empty),
            "--preview=demo" => cli.preview = Some(Preview::Demo),
            "--preview=question" => cli.preview = Some(Preview::Question),
            "--dial" => {
                cli.dial = Some(args.next().ok_or("--dial needs a path")?);
            }
            flag if flag.starts_with('-') => return Err(format!("unknown option `{flag}`")),
            _ if cli.workspace.is_none() => cli.workspace = Some(arg.into()),
            extra => return Err(format!("unexpected argument `{extra}`")),
        }
    }
    Ok(cli)
}
