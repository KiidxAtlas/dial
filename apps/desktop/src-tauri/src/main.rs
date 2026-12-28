// Explorer launches should open only the Desktop window, including for debug builds.
#![cfg_attr(windows, windows_subsystem = "windows")]

use dial_desktop::app::{self, Source};
use dial_desktop::cli::{self, USAGE};
use dial_desktop::launcher::{self, Recents};
use dial_desktop::links::{self, Links};
use dial_desktop::{agent_browser, browser_mcp};

fn main() {
    #[cfg(unix)]
    if std::env::args_os().nth(1).as_deref()
        == Some(std::ffi::OsStr::new(dial_desktop::engine::supervisor::FLAG))
    {
        std::process::exit(dial_desktop::engine::supervisor::serve());
    }

    #[cfg(unix)]
    if std::env::args_os().nth(1).as_deref()
        == Some(std::ffi::OsStr::new(dial_desktop::terminal::HOST_FLAG))
    {
        std::process::exit(dial_desktop::terminal::run_host());
    }

    // The engine starts this binary as the Browser panel's MCP server; it needs nothing else.
    if std::env::args_os().nth(1).as_deref()
        == Some(std::ffi::OsStr::new(agent_browser::BRIDGE_FLAG))
    {
        std::process::exit(browser_mcp::run());
    }

    let cli = match cli::parse(std::env::args_os().skip(1)) {
        Ok(cli) => cli,
        Err(error) => {
            eprintln!("dial-desktop: {error}\n\n{USAGE}");
            std::process::exit(2);
        }
    };
    if cli.help {
        println!("{USAGE}");
        return;
    }

    launcher::import_shell_env();

    let home = launcher::home_dir();
    let recents = Recents::load(Recents::default_file(home.as_deref()));
    let cwd = std::env::current_dir().unwrap_or_default();
    let workspace = launcher::choose_workspace(
        cli.workspace.as_deref(),
        &cwd,
        home.as_deref(),
        &recents.paths,
        &launcher::workspace_app_data_roots(),
    )
    .map(|path| path.canonicalize().unwrap_or(path));
    if let Some(path) = workspace.as_ref().filter(|path| !path.is_dir()) {
        eprintln!("dial-desktop: {} is not a directory", path.display());
        std::process::exit(2);
    }

    let links = Links::new(cli.link.as_deref().map(links::parse));
    let source = match cli.preview {
        Some(kind) => Source::Preview(kind),
        None => {
            let choice = launcher::load_choice(launcher::app_dir(home.as_deref()).as_deref());
            let (program, origin) = launcher::locate_dial(
                cli.dial,
                std::env::var_os("DIAL_BIN"),
                choice.as_ref(),
                std::env::var_os("PATH").as_deref(),
                home.as_deref(),
            );
            launcher::note_engine(&program, origin);
            if let Some(warning) = launcher::choice_ignored(choice.as_ref(), origin) {
                launcher::warn(warning);
            }
            Source::Engine {
                program,
                origin,
                args: cli.rpc_args,
            }
        }
    };

    if let Err(error) = app::run(source, workspace, recents, links) {
        eprintln!("dial-desktop: {error}");
        std::process::exit(1);
    }
}
