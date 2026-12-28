//! `dial ps`: the processes Dial runs (model servers, services) and the tools its sessions
//! started. Backed by `learn::processes`. Every action re-reads the inventory and binds to the
//! selected process's identity before signalling or reading its output.

use std::io::{IsTerminal as _, Write as _};
use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use clap::Subcommand;
use serde_json::Value;

use crate::cli::out::{self, Column, Fit, Role, Style};
use crate::learn::processes;
use crate::units::human_bytes;

const REFRESH: Duration = Duration::from_secs(2);
const FOLLOW_POLL: Duration = Duration::from_millis(500);

#[derive(Debug, Clone, clap::Args)]
pub struct PsArgs {
    #[command(subcommand)]
    pub action: Option<PsAction>,
    /// Print JSON.
    #[arg(short = 'j', long, global = true)]
    pub json: bool,
    /// Refresh the list every two seconds until Ctrl+C.
    #[arg(long, conflicts_with = "json")]
    pub watch: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum PsAction {
    /// List processes (default).
    #[command(alias = "ls")]
    List,
    /// Show one process in detail.
    #[command(alias = "info")]
    Show {
        /// Process id, as shown by `dial ps`.
        #[arg(value_parser = parse_pid)]
        pid: i32,
    },
    /// Print a process's recent output.
    Logs {
        /// Process id, as shown by `dial ps`.
        #[arg(value_parser = parse_pid)]
        pid: i32,
        /// Keep printing new output until the process exits.
        #[arg(short, long)]
        follow: bool,
    },
    /// Ask a process to exit. Models reload on their next use.
    Stop {
        /// Process id, as shown by `dial ps`.
        #[arg(value_parser = parse_pid)]
        pid: i32,
    },
    /// End a process that ignores `stop`.
    Kill {
        /// Process id, as shown by `dial ps`.
        #[arg(value_parser = parse_pid)]
        pid: i32,
    },
    /// Stop a process and start it again with the same command.
    Restart {
        /// Process id, as shown by `dial ps`.
        #[arg(value_parser = parse_pid)]
        pid: i32,
    },
}

/// Runs a `ps` action against the process inventory under `user_dir`. Returns the exit code.
pub fn run(user_dir: &Path, args: &PsArgs) -> Result<i32> {
    let action = args.action.as_ref().unwrap_or(&PsAction::List);
    ensure!(
        !args.watch || *action == PsAction::List,
        "--watch works with the list only; use `dial ps logs <pid> --follow` for output"
    );
    match action {
        PsAction::List if args.watch => watch(user_dir)?,
        PsAction::List => {
            let rows = processes::snapshot(user_dir)?;
            if args.json {
                out::json(&rows)?;
            } else if rows.is_empty() {
                println!("Dial is not running any processes.");
            } else {
                print!("{}", format_table(&Style::stdout(), &rows));
                out::hint("\nOutput: `dial ps logs <pid>` · end one: `dial ps stop <pid>`");
            }
        }
        PsAction::Show { pid } => {
            let rows = processes::snapshot(user_dir)?;
            let row = find_row(&rows, *pid)?;
            if args.json {
                out::json(row)?;
            } else {
                print!("{}", format_detail(row));
            }
        }
        PsAction::Logs { pid, follow } => {
            let identity = identity(user_dir, *pid)?;
            let mut shown = processes::logs(user_dir, *pid, &identity)?;
            print!("{shown}");
            if *follow {
                loop {
                    std::io::stdout().flush()?;
                    std::thread::sleep(FOLLOW_POLL);
                    // The identity check fails once the process exits, which ends the stream.
                    let Ok(latest) = processes::logs(user_dir, *pid, &identity) else {
                        out::hint(&format!("process {pid} exited"));
                        break;
                    };
                    print!("{}", appended(&shown, &latest));
                    shown = latest;
                }
            }
        }
        PsAction::Stop { pid } => control(user_dir, *pid, processes::stop)?,
        PsAction::Kill { pid } => control(user_dir, *pid, processes::kill)?,
        PsAction::Restart { pid } => control(user_dir, *pid, processes::restart)?,
    }
    Ok(0)
}

fn control(
    user_dir: &Path,
    pid: i32,
    act: impl Fn(&Path, i32, &str) -> Result<String>,
) -> Result<()> {
    println!("{}", act(user_dir, pid, &identity(user_dir, pid)?)?);
    Ok(())
}

/// Read from a fresh snapshot, so an action only reaches a process that is listed now.
fn identity(user_dir: &Path, pid: i32) -> Result<String> {
    let rows = processes::snapshot(user_dir)?;
    find_row(&rows, pid)?["identity"]
        .as_str()
        .map(str::to_owned)
        .context("this process has no identity to act on")
}

fn watch(user_dir: &Path) -> Result<()> {
    ensure!(
        std::io::stdout().is_terminal(),
        "--watch needs a terminal; run `dial ps --json` from scripts"
    );
    loop {
        let rows = processes::snapshot(user_dir)?;
        print!("\x1b[2J\x1b[H{}", format_table(&Style::stdout(), &rows));
        println!(
            "\n{} · Ctrl+C to stop",
            crate::ui::text::count_with(rows.len(), "process", "processes")
        );
        std::io::stdout().flush()?;
        std::thread::sleep(REFRESH);
    }
}

/// What `latest` adds to `shown`. Both are bounded tails of one growing log, so `latest` may have
/// lost its start.
fn appended<'a>(shown: &str, latest: &'a str) -> &'a str {
    let overlap = shown
        .char_indices()
        .map(|(start, _)| &shown[start..])
        .find(|tail| latest.starts_with(tail))
        .map_or(0, str::len);
    &latest[overlap..]
}

/// Pids 0 and 1 are never valid targets.
fn parse_pid(raw: &str) -> Result<i32, String> {
    match raw.parse::<i32>() {
        Ok(pid) if pid > 1 => Ok(pid),
        _ => Err("expected a process id from `dial ps`".to_owned()),
    }
}

fn find_row(rows: &[Value], pid: i32) -> Result<&Value> {
    rows.iter()
        .find(|row| row["pid"].as_i64() == Some(i64::from(pid)))
        .with_context(|| format!("Dial runs no process with id {pid}; `dial ps` lists them"))
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or("")
}

fn or_dash(value: &str) -> String {
    if value.is_empty() {
        "-".to_owned()
    } else {
        value.to_owned()
    }
}

fn format_bytes(bytes: Option<u64>) -> String {
    bytes.map_or_else(|| "-".to_owned(), human_bytes)
}

/// The most descriptive name for a row: the model when known, otherwise the project.
fn label(row: &Value) -> String {
    let model = text(&row["model"]);
    if model.is_empty() {
        or_dash(text(&row["project"]))
    } else {
        model.to_owned()
    }
}

/// Models and services belong to Dial itself; everything else was started inside a session.
fn owner(row: &Value) -> &'static str {
    match text(&row["kind"]) {
        "models" | "services" => "Dial",
        _ => "a session",
    }
}

/// One row per process.
fn format_table(style: &Style, rows: &[Value]) -> String {
    const COLUMNS: [Column; 7] = [
        Column::new("PID").role(Role::Accent).right(),
        Column::new("OWNER"),
        Column::new("KIND").drop_at(1),
        Column::new("PHASE"),
        Column::new("MEMORY").right().drop_at(2),
        Column::new("CPU").right().drop_at(3),
        Column::new("LABEL").fit(Fit::Middle(12)),
    ];
    let body: Vec<[String; 7]> = rows
        .iter()
        .map(|row| {
            [
                row["pid"]
                    .as_i64()
                    .map_or_else(|| "-".to_owned(), |pid| pid.to_string()),
                owner(row).to_owned(),
                or_dash(text(&row["kind"])),
                or_dash(text(&row["phase"])),
                format_bytes(row["memory_bytes"].as_u64()),
                row["cpu_percent"]
                    .as_f64()
                    .map_or_else(|| "-".to_owned(), |cpu| format!("{cpu:.1}")),
                label(row),
            ]
        })
        .collect();
    out::table(style, &COLUMNS, &body)
}

/// Key/value detail block for `ps info`.
fn format_detail(row: &Value) -> String {
    let fields = [
        ("pid", row["pid"].to_string()),
        ("parent", row["parent_pid"].to_string()),
        ("kind", or_dash(text(&row["kind"]))),
        ("model", or_dash(text(&row["model"]))),
        ("project", or_dash(text(&row["project"]))),
        ("phase", or_dash(text(&row["phase"]))),
        ("state", or_dash(text(&row["state"]))),
        ("memory", format_bytes(row["memory_bytes"].as_u64())),
        (
            "cpu",
            row["cpu_percent"]
                .as_f64()
                .map_or_else(|| "-".to_owned(), |cpu| format!("{cpu:.1}%")),
        ),
        ("orphaned", row["orphaned"].to_string()),
    ];
    let mut out = String::new();
    for (key, value) in fields {
        out.push_str(&format!("{key:<10} {value}\n"));
    }
    out
}

#[cfg(test)]
mod tests;
