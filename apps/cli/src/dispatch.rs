use crate::args::{
    AuthCommand, Cli, Command, DevCommand, ReliabilityCommand, ScheduleCommand, SessionCommand,
    SkillCommand, WeightsCommand,
};
use crate::chat::chat;
use crate::cmd;
use crate::exit_with;
use crate::overlay::overlay;
use anyhow::{Result, bail};
use dial::cli::cli_modes::Route;
use dial::config::paths::Layout;
use dial::config::types::Config;
use dial::setup;
use std::io::IsTerminal;

/// Match only explicit arguments at the root. Nested commands can have their own `--allow`,
/// `--resume`, `-o`, etc.; those belong to the nested command, not to the chat launch.
const CHAT_OPTIONS: &[(&str, &str)] = &[
    ("prompt", "a message"),
    ("print", "--print"),
    ("output_format", "--output-format"),
    ("allow", "--allow"),
    ("output_schema", "--output-schema"),
    ("output_last_message", "-o/--output-last-message"),
    ("images", "--image"),
    ("print_thoughts", "--print-thoughts"),
    ("continue_session", "-c/--continue"),
    ("resume", "-r/--resume"),
    ("restore", "--restore"),
    ("no_session", "--no-session"),
    ("fork", "--fork"),
    ("from_claude", "--from-claude"),
    ("from_codex", "--from-codex"),
    ("add_dir", "--add-dir"),
];

fn supplied_options<'a>(
    matches: &'a clap::ArgMatches,
    options: &'a [(&'a str, &'a str)],
) -> impl Iterator<Item = (&'a str, &'a str)> {
    options
        .iter()
        .copied()
        .filter(|(id, _)| matches.value_source(id) == Some(clap::parser::ValueSource::CommandLine))
}

/// The model role of a Desktop Companion child process (`DIAL_COMPANION_SESSION`). It selects the
/// model only: tools, skills and approvals stay those of a normal launch, so a Companion turn,
/// typed or spoken, can read, edit and run with the user's approvals. Desktop confines research
/// workers itself by launching them with read-only approval.
fn companion_role(cli: &Cli, print_worker: bool, session: Option<&str>) -> Option<&'static str> {
    if !matches!(cli.command, Some(Command::Rpc { .. })) || print_worker {
        return None;
    }
    match session {
        Some("conversation") => Some(dial::config::schema::COMPANION_ROLE),
        Some("worker") => Some("task"),
        _ => None,
    }
}

/// Protocol routes (`--mode rpc|acp`, `dial rpc`, `dial acp`) run their own server and never reach
/// the chat path, so a chat, print or session option would be dropped without a word. Refuse those
/// combinations before any config is read or any server starts.
fn validate_protocol_invocation(
    cli: &Cli,
    matches: &clap::ArgMatches,
) -> Result<Option<dial::cli::cli_modes::Resolved>> {
    use dial::cli::cli_modes::Route;
    use dial::repl::OutputFormat;
    let subcommand_route = match cli.command {
        Some(Command::Rpc { .. }) => Some(Route::Rpc),
        Some(Command::Acp) => Some(Route::Acp),
        _ => None,
    };
    // `dial rpc` selects the RPC route as `--mode rpc` does, so `--no-ui` is satisfied by either.
    let no_ui = cli.no_ui && subcommand_route != Some(Route::Rpc);
    let resolved =
        dial::cli::cli_modes::resolve(cli.mode.as_deref(), no_ui).map_err(anyhow::Error::msg)?;
    let mode_route = resolved.map(|mode| mode.route);
    if let (Some(sub), Some(mode)) = (subcommand_route, mode_route)
        && sub != mode
    {
        bail!(
            "--mode {} conflicts with `dial {}`; pass one protocol",
            cli.mode.as_deref().unwrap_or_default(),
            if sub == Route::Rpc { "rpc" } else { "acp" }
        );
    }
    let protocol = match subcommand_route.or(mode_route) {
        Some(Route::Rpc) => "RPC",
        Some(Route::Acp) => "ACP",
        Some(Route::Chat) | None => return Ok(resolved),
    };
    if subcommand_route.is_none() && cli.command.is_some() {
        // No protocol subcommand, so the route came from `--mode`; quote it as typed.
        bail!(
            "--mode {} cannot be combined with a subcommand other than rpc or acp",
            cli.mode.as_deref().unwrap_or_default()
        );
    }
    let rejected: Vec<_> = supplied_options(matches, CHAT_OPTIONS)
        // Explicit text is a supported compatibility no-op for RPC/ACP.
        .filter(|(id, _)| *id != "output_format" || cli.output_format != OutputFormat::Text)
        .map(|(_, flag)| flag)
        .collect();
    if !rejected.is_empty() {
        bail!(
            "{} cannot be used with {protocol}; the protocol server does not run the chat path. Remove them, or use an interactive or print session",
            rejected.join(", ")
        );
    }
    Ok(resolved)
}

fn validate_subcommand_invocation(cli: &Cli, matches: &clap::ArgMatches) -> Result<()> {
    let Some(command) = &cli.command else {
        return Ok(());
    };
    let dev = match command {
        Command::Dev { command } | Command::Developer(command) => Some(command),
        _ => None,
    };
    if matches!(command, Command::Rpc { .. } | Command::Acp)
        || matches!(
            dev,
            Some(DevCommand::Weights {
                action: WeightsCommand::Improve { .. }
            })
        )
    {
        // Protocol routes have their own validation; weights improve launches ordinary chat.
        return Ok(());
    }

    let review = matches!(command, Command::Review(_));
    // These handlers can pass resolved launch config overlays to an agent. Private chat
    // constructs a tool-free provider request, and early-return commands never apply the overlays.
    let uses_launch_config = matches!(
        dev,
        Some(DevCommand::Benchmark { .. } | DevCommand::Improve(_))
    );
    let config_options: &[(&str, &str)] = if uses_launch_config {
        &[]
    } else {
        &[
            ("plan", "--plan"),
            ("hide_thinking", "--hide-thinking"),
            ("hook", "--hook"),
            ("tools", "--tools"),
            ("no_tools", "--no-tools"),
            ("no_rules", "--no-rules"),
            ("no_lsp", "--no-lsp"),
            ("no_pty", "--no-pty"),
            ("no_title", "--no-title"),
        ]
    };
    let rejected: Vec<_> = supplied_options(matches, CHAT_OPTIONS)
        .chain(supplied_options(
            matches,
            &[
                ("mode", "--mode"),
                ("goal", "--goal"),
                ("advisor", "--advisor"),
                ("external_thinking", "--external-thinking"),
                ("read_only_dir", "--read-only-dir"),
                ("max_time", "--max-time"),
                ("system_prompt", "--system-prompt"),
                ("system_prompt_template", "--system-prompt-template"),
                ("append_system_prompt", "--append-system-prompt"),
                ("append_system_prompt_local", "--append-system-prompt-local"),
                ("no_skills", "--no-skills"),
                ("skills", "--skills"),
            ],
        ))
        .chain(supplied_options(matches, config_options))
        .filter(|(id, _)| !(review && matches!(*id, "mode" | "output_format" | "allow")))
        .map(|(_, flag)| flag)
        .collect();
    if !rejected.is_empty() {
        let mut name = String::from("dial");
        let mut current = matches;
        while let Some((part, nested)) = current.subcommand() {
            name.push(' ');
            name.push_str(part);
            current = nested;
        }
        bail!(
            "{} cannot be used with `{name}`; remove them or use an interactive or print session",
            rejected.join(", ")
        );
    }
    Ok(())
}

pub(crate) fn real_main(
    mut cli: Cli,
    matches: &clap::ArgMatches,
    argv: Option<&[std::ffi::OsString]>,
) -> Result<()> {
    // `None` denotes the worker after it consumed its launch-only preamble.
    let print_worker = argv.is_none();
    let resolved_mode = validate_protocol_invocation(&cli, matches)?;
    validate_subcommand_invocation(&cli, matches)?;
    cli.command = cli.command.map(Command::normalized);
    if print_worker {
        // The private preamble must never dispatch arbitrary public CLI handlers.
        anyhow::ensure!(
            !cli.build_info
                && !cli.restore
                && matches!(
                    cli.command,
                    None | Some(
                        Command::Review(_)
                            | Command::Developer(DevCommand::Weights {
                                action: WeightsCommand::Improve { .. }
                            })
                    )
                )
                && resolved_mode.is_none_or(|mode| mode.route == Route::Chat),
            "not a print launch"
        );
    }
    if let Some(Command::Completions { shell }) = &cli.command {
        return crate::complete::run(*shell, cli.yes);
    }
    if let Some(Command::Man { dir }) = &cli.command {
        return crate::complete::man(dir.as_deref());
    }
    if let Some(Command::Update {
        version,
        check,
        json,
    }) = &cli.command
    {
        if *check {
            return cmd::update::check(*json);
        }
        return cmd::update::run(version.as_deref());
    }
    if let Some(mode) = resolved_mode {
        cli.output_format = mode.output;
    }
    let cwd = match &cli.dir {
        Some(dir) => dir.clone(),
        None => std::env::current_dir()?,
    };
    if matches!(
        cli.command,
        Some(Command::Rpc {
            text_generation: true,
            ..
        })
    ) {
        return dial::rpc::run_text_generation(&cwd);
    }
    if matches!(
        cli.command,
        Some(Command::Rpc {
            provider_admin: true,
            ..
        })
    ) {
        let unused = matches.ids().find(|id| {
            matches.value_source(id.as_str()) == Some(clap::parser::ValueSource::CommandLine)
                && id.as_str() != "dir"
        });
        if let Some(id) = unused {
            bail!(
                "--{} cannot be used with provider administration",
                id.as_str().replace('_', "-")
            );
        }
        return dial::rpc::run_provider_admin(&cwd, cli.dir.is_some());
    }
    let layout = Layout::discover(&cwd)?;
    if let Some(Command::Sessions {
        action: Some(SessionCommand::Resume { id }),
        json,
        ..
    }) = &cli.command
    {
        anyhow::ensure!(
            cli.interactive_chat() && !json,
            "`dial sessions resume` opens the interactive UI; for one answer use `dial -r <id> -p <prompt>`"
        );
        cli.resume =
            Some(dial::cli::session_ref::resolve_or_pick(&layout, false, id.as_deref())?.id);
        cli.command = None;
    }
    let improving = weights_improve_prompt(&cli);
    if let Some(prompt) = &improving {
        cli.prompt = vec![prompt.clone()];
    }
    if matches!(cli.command, Some(Command::Review(_))) && !print_worker {
        return crate::print_client::run(cli, &layout, argv.expect("validated frontend"), matches);
    }
    match &cli.command {
        Some(Command::ProviderBatch(args)) => {
            return dial::cli::provider_batches::run(&layout, args);
        }
        Some(Command::Stats {
            json,
            serve,
            port,
            range,
            by,
        }) => {
            let config = Config::load(&layout, Some(overlay(&cli)?))?;
            return dial::cli::stats::run(
                &layout.user_dir,
                &config.stats,
                &dial::cli::stats::Request {
                    json: *json,
                    serve: *serve,
                    port: *port,
                    range,
                    by: *by,
                },
            );
        }
        Some(Command::Relay { bind }) => return dial::collab::server::serve(*bind),
        Some(Command::Share {
            id,
            endpoint,
            gist,
            whole_journal,
            json,
        }) => {
            return cmd::sessions::share(&cli, &layout, id, endpoint, *gist, *whole_journal, *json);
        }
        Some(Command::Developer(DevCommand::Reliability { json, action })) => {
            return or_default(
                action.as_ref(),
                *json,
                |json| ReliabilityCommand::Status { json },
                |action| cmd::inspection::reliability(&cli, &layout, action),
            );
        }
        Some(Command::Developer(DevCommand::Policy { prompt, json })) => {
            return cmd::inspection::policy(&cli, &layout, prompt, *json);
        }
        Some(Command::Developer(DevCommand::Steering { action })) => {
            return cmd::steering::run(&cli, &layout, action);
        }
        Some(Command::Developer(DevCommand::Weights { action }))
            if !matches!(action, WeightsCommand::Improve { .. }) =>
        {
            return cmd::weights::run(&cli, &layout, action);
        }
        Some(Command::Experience { json }) => {
            let report = dial::storage::experience::Experience::open(&layout)?.inspect()?;
            if *json {
                dial::cli::out::json(&report)?;
            } else {
                dial::cli::out::prose(&with_session_note(&dial::storage::experience::render(
                    &report,
                )));
            }
            return Ok(());
        }
        Some(Command::Understanding { query, json, full }) => {
            let report = dial::tools::codebase::Codebase::open(&layout)?.understanding(
                query.as_deref().unwrap_or(""),
                &std::sync::atomic::AtomicBool::new(false),
            )?;
            if *json {
                dial::cli::out::json(&report)?;
            } else {
                let limit = if *full { usize::MAX } else { 5 };
                let text =
                    with_session_note(&dial::tools::codebase::render_understanding(&report, limit));
                let width = dial::cli::out::Style::stdout().width;
                dial::cli::out::page(&format!("{}\n", dial::cli::out::wrap(&text, width)));
            }
            return Ok(());
        }
        Some(Command::Skills { json, action }) => {
            return or_default(
                action.as_ref(),
                *json,
                |json| SkillCommand::List { json },
                |action| cmd::skills::run(&cli, &layout, action),
            );
        }
        Some(Command::Developer(DevCommand::Omni { action })) => {
            return cmd::omni::run(&cli, &layout, action);
        }
        Some(Command::Developer(DevCommand::Laya { .. })) => {
            bail!(
                "Laya is retired. Checkpoints cannot be imported. Run `dial omni install`, then `dial omni start` and verify with `dial omni check` in another terminal."
            );
        }
        Some(Command::Schedule { json, action }) => {
            return or_default(
                action.as_ref(),
                *json,
                |json| ScheduleCommand::List { json },
                |action| cmd::schedule::run(&cli, &layout, action),
            );
        }
        Some(Command::Setup) => {
            return setup::run(
                &layout,
                cli.model.as_deref(),
                dial::learn::worker::capabilities,
            );
        }
        Some(Command::Doctor {
            fix,
            yes,
            use_path,
            use_default,
            all,
            json,
            report,
        }) => {
            if *report {
                return cmd::doctor::bug_report(&cli, &layout, *json);
            }
            if let Some(id) = fix
                .as_deref()
                .filter(|_| *use_default || use_path.is_some())
            {
                return cmd::doctor::choose_executable(&layout, id, use_path.as_deref());
            }
            return cmd::doctor::run(&cli, &layout, fix, *yes, *all, *json);
        }
        Some(Command::Login { provider, json }) => {
            return cmd::login::run(&layout, provider.as_deref(), *json);
        }
        Some(Command::Auth { json, action }) => {
            return or_default(
                action.as_ref(),
                *json,
                |json| AuthCommand::Accounts {
                    provider: None,
                    json,
                    action: None,
                },
                |action| cmd::auth::run(&layout, action, cli.yes),
            );
        }
        Some(Command::Sessions { all, json, action }) => {
            return cmd::sessions::run(&layout, &cwd, *all, *json, cli.yes, action);
        }
        Some(Command::Annotate(args)) => {
            return dial::cli::annotate::run(&layout, args);
        }
        Some(Command::Config(args)) => {
            return exit_with(dial::cli::config_models::run_config_with_overlay(
                &cwd,
                args,
                Some(overlay(&cli)?),
            )?);
        }
        Some(Command::Commit(args)) => {
            let config = Config::load(&layout, Some(overlay(&cli)?))?;
            return exit_with(dial::cli::commit::run(
                &config,
                &cwd,
                args,
                cli.model.as_deref(),
            )?);
        }
        Some(Command::Models(args)) => {
            return exit_with(dial::cli::config_models::run_models(
                &cwd,
                args,
                Some(overlay(&cli)?),
            )?);
        }
        Some(Command::Images(args)) => {
            return exit_with(dial::cli::images::run(&layout, args.clone())?);
        }
        Some(Command::Attach { session }) => {
            return exit_with(dial::cli::watch::attach(&layout, session)?);
        }
        Some(Command::Watch(args)) => {
            return exit_with(dial::cli::watch::run(&layout, args.clone())?);
        }
        Some(Command::Run(args)) => {
            return exit_with(dial::cli::run::run(&layout, args)?);
        }
        Some(Command::Developer(DevCommand::Gc(args))) => {
            return exit_with(dial::cli::gc::run(&layout, args.clone())?);
        }
        Some(Command::Developer(DevCommand::Rules(args))) => {
            let config = Config::load(&layout, Some(overlay(&cli)?))?;
            return exit_with(dial::cli::rules::run(&layout, &cwd, &config, args)?);
        }
        Some(Command::Developer(DevCommand::EditBench(args))) => {
            return exit_with(dial::cli::edit_bench::run(args)?);
        }
        Some(Command::BrowserRelay(args)) => {
            return exit_with(dial::cli::browser_relay::run(&layout, args.clone())?);
        }
        Some(Command::Developer(DevCommand::Anonymize(args))) => {
            return exit_with(dial::cli::anonymize::run(&layout, args.clone())?);
        }
        Some(Command::Ps(args)) => {
            return exit_with(dial::cli::ps::run(&layout.user_dir, args)?);
        }
        Some(Command::Review(args)) => {
            let run = args.run(&layout)?;
            let table = overlay(&cli)?;
            let config = Config::load(&layout, Some(table.clone()))?.for_coding();
            let options = dial::rpc::PrintOptions {
                overlay: table,
                review: Some(run),
                ..Default::default()
            };
            return dial::rpc::run_print_engine(layout, config, options);
        }
        Some(Command::Search(args)) => {
            let config = Config::load(&layout, Some(overlay(&cli)?))?;
            return dial::cli::search::run(&layout, &config, args);
        }
        Some(Command::Lsp(args)) => {
            let config = Config::load(&layout, Some(overlay(&cli)?))?;
            return exit_with(dial::cli::lsp::run(&layout, &config, args)?);
        }
        _ => {}
    }
    if improving.is_some() {
        // The remaining print or independently owned launch uses the same opening message.
        cli.command = None;
    }
    if let Some(argv) = argv
        && cli.command.is_none()
        && !cli.interactive_chat()
        && resolved_mode.is_none_or(|mode| mode.route == Route::Chat)
    {
        return crate::print_client::run(cli, &layout, argv, matches);
    }
    let mut table = overlay(&cli)?;
    if improving.is_some() {
        enable_weights_improve(&cli, &layout, &mut table)?;
    }
    // Desktop scopes this to dedicated child processes. The ordinary RPC/CLI launch is unchanged.
    let companion_role = companion_role(
        &cli,
        print_worker,
        std::env::var("DIAL_COMPANION_SESSION").ok().as_deref(),
    );
    let mode = dial::cli::mode_flags::resolve(
        &cli.mode_args,
        dial::cli::mode_flags::LaunchContext {
            interactive: !print_worker && cli.interactive_chat(),
            resumes_session: cli.continue_session || cli.restore || cli.resume.is_some(),
            has_positional_prompt: !cli.prompt.is_empty(),
            has_piped_input: !std::io::stdin().is_terminal(),
            no_tools: cli.tool_flags.no_tools,
        },
    )?;
    mode.merge_into_overlay(&mut table);
    let base = Config::load(&layout, Some(table.clone()))?;
    let base_overlay = table.clone();
    let extra_known_tools: Vec<String> = base.tools.keys().cloned().collect();
    let apply_tools = if cli.command.is_none()
        || matches!(cli.command, Some(Command::Rpc { .. } | Command::Acp))
    {
        dial::cli::tool_flags::apply_for_launch
    } else {
        dial::cli::tool_flags::apply
    };
    let tool_settings = apply_tools(
        &cli.tool_flags,
        &mut table,
        &base.integrations,
        &extra_known_tools,
    )?;
    if !tool_settings.blocked.is_empty() {
        let reasons: Vec<String> = tool_settings
            .blocked
            .iter()
            .map(|b| format!("{}: {}", b.flag, b.reason))
            .collect();
        bail!("unsupported flags: {}", reasons.join("; "));
    }
    let launch = dial::cli::launch::agent_launch(&tool_settings, &cli.model_flags);
    for note in tool_settings
        .partial
        .iter()
        .chain(tool_settings.notes.iter())
    {
        eprintln!("note: {}: {}", note.flag, note.reason);
    }
    // Tool flags can affect launch settings without changing the config overlay.
    let config = if table == base_overlay {
        base
    } else {
        Config::load(&layout, Some(table.clone()))?
    };
    let before_model_flags = config.clone();
    let config = dial::cli::model_scope::apply(&layout, config, &cli.model_flags)?;
    let config = dial::cli::model_flags::apply(config, &cli.model_flags)?;
    let config = mode.apply_plan_model(config)?;
    let config = match companion_role {
        Some(role) if config.role_selection(role).is_some() => config.for_role(role),
        _ => config,
    };
    dial::cli::model_flags::capture_overlay(&mut table, &before_model_flags, &config)?;
    if matches!(cli.command, Some(Command::Private)) {
        return crate::chat::private(&layout, &config);
    }
    let route = resolved_mode.map(|mode| mode.route);
    if matches!(cli.command, Some(Command::Rpc { .. }))
        || route == Some(dial::cli::cli_modes::Route::Rpc)
    {
        mode.validate_protocol("RPC")?;
        start_github_webhook();
        let id = match &cli.command {
            Some(Command::Rpc { session_id, .. }) => session_id.as_deref(),
            _ => None,
        };
        return dial::rpc::run_with_rpc_launch(layout, config.for_coding(), launch, table, id);
    }
    if matches!(cli.command, Some(Command::Acp)) || route == Some(dial::cli::cli_modes::Route::Acp)
    {
        mode.validate_protocol("ACP")?;
        return dial::acp::run_with_launch(layout, config.for_coding(), launch);
    }
    if let Some(Command::Developer(DevCommand::Benchmark {
        manifest,
        baseline,
        report,
        profiles,
        checkpoint,
        resume,
        ablate_assistance,
        allow_remote,
        isolated_auth,
        ..
    })) = cli.command.as_ref()
    {
        if *ablate_assistance {
            anyhow::ensure!(
                baseline.is_none() && profiles.is_none() && checkpoint.is_none(),
                "--ablate-assistance cannot be combined with --baseline, --profiles or --checkpoint"
            );
            return cmd::benchmark::run_assist(
                &layout,
                &config,
                manifest
                    .as_deref()
                    .unwrap_or(std::path::Path::new("examples/benchmarks/efficiency.toml")),
                report.as_deref(),
                *allow_remote,
                !*isolated_auth,
            );
        }
        let manifest = manifest.as_deref().ok_or_else(|| {
            anyhow::anyhow!("benchmark requires a suite manifest (or --ablate-assistance)")
        })?;
        return cmd::benchmark::run(
            &layout,
            &config,
            cmd::benchmark::RunOptions {
                manifest,
                baseline: baseline.as_deref(),
                report_path: report.as_deref(),
                profiles_path: profiles.as_deref(),
                checkpoint_path: checkpoint.as_deref(),
                resume: *resume,
                share_auth: !*isolated_auth,
            },
        );
    }
    if let Some(Command::Developer(DevCommand::Improve(cmd))) = cli.command {
        return cmd::improve::run(cmd, &layout, config);
    }
    if let Some(Command::Learn { args }) = cli.command {
        return run_external_plugin("learn", &args, Some(layout.user_dir.as_path()));
    }
    if let Some(Command::Serve {
        idle_timeout,
        status,
        stop,
        json,
    }) = cli.command
    {
        return cmd::serve::run(&layout, idle_timeout, status, stop, json);
    }
    if !print_worker {
        start_github_webhook();
    }
    chat(
        cli,
        layout,
        (config, table),
        launch,
        tool_settings.add_dirs,
        mode,
        print_worker,
    )
}

fn start_github_webhook() {
    if let Err(error) = dial::tools::vcs::github_webhook::start_from_env() {
        eprintln!("GitHub webhook unavailable; CI watches will poll: {error}");
    }
}

fn weights_improve_prompt(cli: &Cli) -> Option<String> {
    match &cli.command {
        Some(Command::Developer(DevCommand::Weights {
            action: WeightsCommand::Improve { goal },
        })) => Some(dial::weights::improvement_prompt(&goal.join(" "))),
        _ => None,
    }
}

fn enable_weights_improve(cli: &Cli, layout: &Layout, table: &mut toml::Table) -> Result<()> {
    let mut config = dial::cli::model_flags::apply(
        Config::load(layout, Some(table.clone()))?,
        &cli.model_flags,
    )?;
    dial::weights::enable_improvement(&mut config)?;
    table.insert(
        "integrations".into(),
        toml::Value::Array(config.integrations.into_iter().map(Into::into).collect()),
    );
    Ok(())
}

fn run_external_plugin(
    plugin: &str,
    args: &[String],
    dial_home: Option<&std::path::Path>,
) -> Result<()> {
    let paths = dial_config::PluginPaths::from_env(dial_home);
    let Some(binary) = paths.resolve(plugin) else {
        bail!(
            "optional plugin `dial-{plugin}` is not installed.\n\
             Install `dial-{plugin}` from https://github.com/KiidxAtlas/dial-{plugin} \
             on PATH or into $DIAL_HOME/plugins/dial-{plugin}."
        );
    };
    let status = std::process::Command::new(&binary)
        .args(args)
        .stdin(std::process::Stdio::inherit())
        .stdout(std::process::Stdio::inherit())
        .stderr(std::process::Stdio::inherit())
        .status()?;
    if !status.success() {
        return exit_with(status.code().unwrap_or(1));
    }
    Ok(())
}

/// Runs a command group: its action, or its listing when only the group was named. `--json` before
/// an action would be dropped silently, so it is refused.
fn or_default<T>(
    action: Option<&T>,
    json: bool,
    listing: impl FnOnce(bool) -> T,
    run: impl FnOnce(&T) -> Result<()>,
) -> Result<()> {
    match action {
        Some(_) if json => bail!("put --json after the subcommand, for example `list --json`"),
        Some(action) => run(action),
        None => run(&listing(json)),
    }
}

/// Reports shared with the interactive UI name slash commands; from the shell, say where they run.
fn with_session_note(text: &str) -> String {
    let mentions_slash = text.split_whitespace().any(|word| {
        // `/settings` is a command; `/home/me/project` is a path.
        word.len() > 1
            && word.starts_with('/')
            && !word[1..].contains('/')
            && word[1..].starts_with(|c: char| c.is_ascii_lowercase())
    });
    if mentions_slash {
        format!(
            "{}\n\n/commands above run inside an interactive `dial` session.",
            text.trim_end()
        )
    } else {
        text.to_owned()
    }
}

#[cfg(test)]
mod tests;
