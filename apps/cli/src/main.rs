mod args;
mod chat;
mod cmd;
mod complete;
mod dispatch;
mod fix;
mod help;
mod overlay;
mod print_client;

use anyhow::Result;
use dial::repl::{OutputFormat, PrintExit, PrintUi};
use dispatch::real_main;

/// Maps a CLI subcommand's exit code onto the process: 0 is success, anything else exits with it.
fn exit_with(code: i32) -> Result<()> {
    if code == 0 {
        Ok(())
    } else {
        flush_or_exit(code)
    }
}

fn main() {
    dial::install_tls_provider();
    dial::install_build_identity();
    // Re-exec target for the built-in shell (`shell.backend = "embedded"`); never reaches the CLI parser.
    #[cfg(feature = "embedded-shell")]
    {
        let mut args = std::env::args_os().skip(1);
        if args
            .next()
            .is_some_and(|a| a == dial::embedded_shell::HOST_ARG)
        {
            let script = args
                .next()
                .map(std::path::PathBuf::from)
                .unwrap_or_default();
            let state = args.next().map(std::path::PathBuf::from);
            std::process::exit(dial::embedded_shell::run_host_with_state(
                &script,
                state.as_deref(),
            ));
        }
    }
    #[cfg(target_os = "linux")]
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == dial::tools::exec::sandbox::fork_fence::PROBE_ARG)
    {
        std::process::exit(dial::tools::exec::sandbox::fork_fence::probe_main());
    }
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == dial::tools::exec::background::durable::OWNER_ARG)
    {
        std::process::exit(dial::tools::exec::background::durable::owner_main());
    }
    // Re-exec target inside the Linux sandbox's network namespace: bridges the filtering proxy.
    #[cfg(target_os = "linux")]
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == dial::tools::exec::sandbox::netproxy::BRIDGE_ARG)
    {
        std::process::exit(dial::tools::exec::sandbox::netproxy::bridge_main());
    }
    // Re-exec target that drops to Low integrity and/or denies child processes before running
    // a sandboxed Windows command or an `eval` kernel.
    #[cfg(windows)]
    if std::env::args_os().nth(1).is_some_and(|arg| {
        arg == dial::tools::exec::sandbox::low_integrity::LAUNCH_ARG
            || arg == dial::tools::exec::sandbox::low_integrity::CHILD_FENCE_ARG
            || arg == dial::tools::exec::sandbox::APPCONTAINER_LAUNCH_ARG
    }) {
        std::process::exit(dial::tools::exec::sandbox::low_integrity::launcher_main());
    }
    // Re-exec target for isolated document parsing; never reaches the CLI parser.
    if std::env::args_os()
        .nth(1)
        .is_some_and(|a| a == dial::tools::documents::DOCUMENT_WORKER_ARG)
    {
        dial::tools::documents::document_worker_main();
    }
    // Re-exec target for the embedded JavaScript engine used by `eval` when Node is absent.
    #[cfg(feature = "embedded-js")]
    if std::env::args_os()
        .nth(1)
        .is_some_and(|a| a == dial::tools::exec::eval::EMBEDDED_JS_WORKER_ARG)
    {
        std::process::exit(dial::tools::exec::eval::embedded_js_worker_main());
    }
    // Release probes bypass configuration/onboarding and never need model credentials.
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == "__installed-smoke")
    {
        if let Err(error) = cmd::installed_smoke::run(std::env::args_os().skip(2)) {
            eprintln!("installed smoke failed: {error:#}");
            std::process::exit(1);
        }
        return;
    }
    dial::exit_quietly_on_closed_stdout();
    complete::answer_request();
    let argv: Vec<_> = std::env::args_os().collect();
    if argv.len() == 3 && argv[1] == "rpc" && argv[2] == "--print-worker" {
        print_client::worker();
        flush_or_exit(0);
    }
    let (cli, matches) = args::parse(argv.clone());
    if let Some(suggestion) = args::mistyped_subcommand(&cli, &argv) {
        args::mistyped_subcommand_error(&cli.prompt[0], &suggestion).exit();
    }
    dial::cli::out::configure(dial::cli::out::Options {
        color: cli.color,
        quiet: cli.quiet,
        verbose: cli.verbose,
        no_pager: cli.no_pager,
    });
    if cli.build_info {
        println!(
            "{}",
            serde_json::to_string_pretty(&dial::build_info::report()).unwrap()
        );
        flush_or_exit(0);
    }
    let format = dial::cli::cli_modes::resolve(cli.mode.as_deref(), cli.no_ui)
        .ok()
        .flatten()
        .map_or(cli.output_format, |mode| mode.output);
    let started = std::time::Instant::now();
    if let Err(error) = real_main(cli, &matches, Some(&argv)) {
        if let Some(exit) = error.downcast_ref::<PrintExit>() {
            flush_or_exit(exit.0);
        }
        eprintln!("error: {error:#}");
        if format != OutputFormat::Text {
            let mut ui = PrintUi::new(format, Vec::new());
            let _ = ui.finish(None, Some(&format!("{error:#}")), None, started.elapsed());
        } else if args::wants_json(&matches) {
            dial::cli::out::json_error(&format!("{error:#}"));
        } else {
            fix::offer(&format!("{error:#}"));
        }
        flush_or_exit(1);
    }
    flush_or_exit(0);
}

/// Drains buffered stdout (bounded) so final output is never lost, then exits with `code`.
fn flush_or_exit(code: i32) -> ! {
    dial::telemetry::shutdown();
    dial::llm::ollama::serve::shutdown();
    if let Err(error) = dial::flush_stdout_on_exit() {
        // The reader went away (`dial … | head`): the output it wanted was delivered.
        if error.kind() == std::io::ErrorKind::BrokenPipe {
            std::process::exit(if code == 0 {
                dial::CLOSED_STDOUT_STATUS
            } else {
                code
            });
        }
        eprintln!("error: stdout flush failed: {error}");
        std::process::exit(if code == 0 { 1 } else { code });
    }
    std::process::exit(code)
}
