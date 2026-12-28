//! Shell completion and man pages. The shell script asks `dial` for candidates, so sessions,
//! settings and models complete as well as flags.

use anyhow::{Context, Result, bail};
use clap_complete::engine::{ArgValueCandidates, CompletionCandidate};
use clap_complete::env::{CompleteEnv, Shells};
use dial::cli::out;
use dial::config::paths::Layout;
use std::path::{Path, PathBuf};

/// Set by the completion script when it asks for candidates.
const VARIABLE: &str = "DIAL_COMPLETE";
/// Most recent sessions offered.
const MAX_SESSIONS: usize = 40;
/// Widest description beside a candidate; shells do not shorten them.
const MAX_HELP: usize = 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum Target {
    /// Turn completion on for the current shell.
    Install,
    Bash,
    Elvish,
    Fish,
    #[value(alias = "pwsh")]
    Powershell,
    Zsh,
}

impl Target {
    fn name(self) -> &'static str {
        match self {
            Self::Install => "install",
            Self::Bash => "bash",
            Self::Elvish => "elvish",
            Self::Fish => "fish",
            Self::Powershell => "powershell",
            Self::Zsh => "zsh",
        }
    }

    fn from_shell(path: &str) -> Option<Self> {
        let name = Path::new(path).file_stem()?.to_str()?;
        [Self::Bash, Self::Elvish, Self::Fish, Self::Zsh]
            .into_iter()
            .find(|shell| shell.name() == name)
    }
}

/// Answers a completion request and exits; returns when this is an ordinary run.
pub(crate) fn answer_request() {
    CompleteEnv::with_factory(completing_command)
        .var(VARIABLE)
        .bin("dial")
        .completer("dial")
        .complete();
}

pub(crate) fn run(target: Target, yes: bool) -> Result<()> {
    if target == Target::Install {
        return install(yes);
    }
    print_all(script(target)?.as_bytes())
}

/// Writes once, so a closed reader (`| head`) is a quiet exit rather than an error.
fn print_all(text: &[u8]) -> Result<()> {
    if let Err(error) = std::io::Write::write_all(&mut std::io::stdout(), text) {
        if error.kind() == std::io::ErrorKind::BrokenPipe {
            std::process::exit(dial::CLOSED_STDOUT_STATUS);
        }
        return Err(error.into());
    }
    Ok(())
}

fn script(shell: Target) -> Result<String> {
    let shells = Shells::builtins();
    let writer = shells
        .completer(shell.name())
        .with_context(|| format!("no completions for {}", shell.name()))?;
    let mut script = Vec::new();
    writer.write_registration(VARIABLE, "dial", "dial", "dial", &mut script)?;
    let script = String::from_utf8(script)?;
    if shell != Target::Zsh {
        return Ok(script);
    }
    // Sourced before `compinit`, `compdef` does not exist yet. Installed as an autoloaded `_dial`,
    // the first Tab only defines the completer, so it is also called once.
    let (first, rest) = script.split_once('\n').context("empty zsh script")?;
    Ok(format!(
        "{first}\n(( $+functions[compdef] )) || {{ autoload -Uz compinit && compinit }}\n{rest}\
         if [[ \"$funcstack[1]\" == _dial ]]; then _clap_dynamic_completer_dial; fi\n"
    ))
}

/// The startup line for a shell, and the file it belongs in when Dial can edit that file.
fn setup(
    shell: Target,
    home: &Path,
    env: &dyn Fn(&str) -> Option<String>,
) -> (String, Option<PathBuf>) {
    let at = |variable: &str, fallback: PathBuf| env(variable).map_or(fallback, PathBuf::from);
    let name = shell.name();
    match shell {
        Target::Fish => (
            "command -q dial; and dial completions fish | source".into(),
            Some(at("XDG_CONFIG_HOME", home.join(".config")).join("fish/completions/dial.fish")),
        ),
        Target::Zsh | Target::Bash => (
            format!("command -v dial >/dev/null && eval \"$(dial completions {name})\""),
            Some(if shell == Target::Zsh {
                at("ZDOTDIR", home.to_owned()).join(".zshrc")
            } else if cfg!(target_os = "macos") {
                home.join(".bash_profile")
            } else {
                home.join(".bashrc")
            }),
        ),
        Target::Elvish => ("eval (dial completions elvish | slurp)".into(), None),
        Target::Powershell | Target::Install => (
            "dial completions powershell | Out-String | Invoke-Expression".into(),
            None,
        ),
    }
}

fn install(yes: bool) -> Result<()> {
    let env = |name: &str| std::env::var(name).ok().filter(|value| !value.is_empty());
    let shell = match env("SHELL").as_deref().map(Target::from_shell) {
        Some(Some(shell)) => shell,
        _ if cfg!(windows) => Target::Powershell,
        _ => bail!(
            "could not tell which shell you use; `dial completions <bash|elvish|fish|powershell|zsh>` prints its script"
        ),
    };
    let home = std::env::home_dir().context("no home directory")?;
    let (line, file) = setup(shell, &home, &env);
    let Some(file) = file else {
        println!(
            "Add this line to your {} profile:\n\n  {line}",
            shell.name()
        );
        return Ok(());
    };
    if std::fs::read_to_string(&file).is_ok_and(|text| text.lines().any(|had| had == line)) {
        println!("Completion is already on in {}.", file.display());
        return Ok(());
    }
    if !out::confirm(&format!("Add Dial completion to {}?", file.display()), yes)? {
        println!("Nothing changed. To do it yourself, add:\n\n  {line}");
        return Ok(());
    }
    append_line(&file, &line).with_context(|| format!("could not update {}", file.display()))?;
    println!(
        "Added completion to {}. Open a new terminal to use it.",
        file.display()
    );
    Ok(())
}

/// Appends without rewriting, so a linked or concurrently edited startup file keeps its content.
fn append_line(file: &Path, line: &str) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut out = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(file)?;
    out.write_all(format!("\n# Dial completion\n{line}\n").as_bytes())
}

/// `dial man`: the main page on stdout, or with `dir` a page for every command.
pub(crate) fn man(dir: Option<&Path>) -> Result<()> {
    let command = crate::args::command();
    match dir {
        Some(dir) => {
            std::fs::create_dir_all(dir)?;
            clap_mangen::generate_to(command, dir)?;
        }
        None => {
            let mut page = Vec::new();
            clap_mangen::Man::new(command).render(&mut page)?;
            print_all(&page)?;
        }
    }
    Ok(())
}

type Source = fn(&Layout) -> Vec<CompletionCandidate>;

/// What completes the argument `id` of the command at `path` (`""` is `dial` itself).
fn source(path: &str, id: &str) -> Option<Source> {
    Some(match (path, id) {
        (_, "model") | ("models find", "pattern") => models,
        ("", "resume")
        | ("share", "id")
        | ("watch", "session")
        | ("sessions show" | "sessions resume" | "sessions delete" | "sessions export", "id") => {
            sessions
        }
        ("attach", "session") => running_sessions,
        ("config get" | "config set" | "config reset", "key") => settings,
        ("ps show" | "ps logs" | "ps stop" | "ps kill" | "ps restart", "pid") => processes,
        ("skills enable" | "skills disable", "name") => skills,
        ("schedule remove", "id") => schedules,
        ("login" | "auth login" | "auth logout" | "auth accounts", "provider") => providers,
        ("doctor", "fix") => capabilities,
        _ => return None,
    })
}

fn completing_command() -> clap::Command {
    attach(crate::args::command(), "")
}

fn attach(command: clap::Command, path: &str) -> clap::Command {
    // `mut_arg` would move each argument to the end and so renumber positionals.
    let command = command.mut_args(|arg| {
        let Some(source) = source(path, arg.get_id().as_str()) else {
            return arg;
        };
        arg.add(ArgValueCandidates::new(move || {
            // Completion must stay silent: no project or an unreadable file offers nothing.
            std::env::current_dir()
                .ok()
                .and_then(|cwd| Layout::discover(&cwd).ok())
                .map(|layout| source(&layout))
                .unwrap_or_default()
        }))
    });
    let names: Vec<String> = command
        .get_subcommands()
        .map(|sub| sub.get_name().to_owned())
        .collect();
    names.iter().fold(command, |command, name| {
        let path = format!("{path} {name}");
        command.mut_subcommand(name, |sub| attach(sub, path.trim_start()))
    })
}

fn candidate(value: impl Into<std::ffi::OsString>, help: &str) -> CompletionCandidate {
    let help = dial::ui::text::ellipsize(&dial::ui::text::one_line(help), MAX_HELP, false);
    CompletionCandidate::new(value).help((!help.is_empty()).then(|| help.into()))
}

fn recent(layout: &Layout) -> Vec<dial::storage::session::SessionInfo> {
    dial::storage::session::Session::list_by_activity(layout, MAX_SESSIONS).unwrap_or_default()
}

fn sessions(layout: &Layout) -> Vec<CompletionCandidate> {
    std::iter::once(candidate("latest", "The latest session"))
        .chain(recent(layout).iter().map(|s| candidate(&s.id, &s.title)))
        .collect()
}

fn running_sessions(layout: &Layout) -> Vec<CompletionCandidate> {
    recent(layout)
        .iter()
        .filter(|s| dial::storage::session::Session::open_elsewhere(&s.path))
        .map(|s| candidate(&s.id, &s.title))
        .collect()
}

fn settings(_: &Layout) -> Vec<CompletionCandidate> {
    dial::config::schema::registry()
        .iter()
        .map(|setting| candidate(setting.path, setting.label))
        .collect()
}

/// Downloaded models and the ones settings name; asking providers would make Tab wait.
fn models(layout: &Layout) -> Vec<CompletionCandidate> {
    let local = dial::llm::catalog::downloaded_local_models(&layout.user_dir)
        .into_iter()
        .map(|entry| (entry.label, "downloaded"));
    let named = dial::config::types::Config::load(layout, None)
        .map(|config| {
            std::iter::once(config.selection())
                .chain(config.model_favorites.iter().cloned())
                .chain(config.model_roles.values().cloned())
                .map(|selection| (selection.model, "in settings"))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let mut seen = std::collections::BTreeSet::new();
    local
        .chain(named)
        // A downloaded model's setting is its path; its label is already offered.
        .filter(|(name, _)| !name.is_empty() && !Path::new(name).is_absolute())
        .filter(|(name, _)| seen.insert(name.clone()))
        .map(|(name, help)| candidate(name, help))
        .collect()
}

fn processes(layout: &Layout) -> Vec<CompletionCandidate> {
    dial::learn::processes::snapshot(&layout.user_dir)
        .unwrap_or_default()
        .iter()
        .filter_map(|row| {
            let help = row["kind"].as_str().unwrap_or_default();
            Some(candidate(row["pid"].as_i64()?.to_string(), help))
        })
        .collect()
}

fn skills(layout: &Layout) -> Vec<CompletionCandidate> {
    dial::storage::skills::management::installed(layout)
        .unwrap_or_default()
        .iter()
        .map(|(skill, _)| candidate(&skill.name, &skill.description))
        .collect()
}

fn schedules(layout: &Layout) -> Vec<CompletionCandidate> {
    dial::schedule::Store::new(layout)
        .and_then(|store| store.load())
        .unwrap_or_default()
        .iter()
        .map(|entry| candidate(&entry.id, &entry.prompt))
        .collect()
}

fn providers(layout: &Layout) -> Vec<CompletionCandidate> {
    dial::llm::auth_service::list_providers(&layout.user_dir)
        .iter()
        .map(|row| candidate(row.provider, row.name))
        .collect()
}

fn capabilities(_: &Layout) -> Vec<CompletionCandidate> {
    dial::setup::deps::RECIPES
        .iter()
        .map(|recipe| candidate(recipe.id, recipe.title))
        .collect()
}

#[cfg(test)]
mod tests;
