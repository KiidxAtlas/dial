mod integration;
mod progress;
mod rpc;

use anyhow::{Context, Result, bail, ensure};
use dial::{
    benchmark::{
        AssistanceOverrides, BenchmarkProfile, BenchmarkReport, BenchmarkSuite, CommandCheck,
        EfficiencyOverrides, ExperimentalOverrides, MachineBenchmarkPolicy, MachineBenchmarkReport,
        MachineConfiguration, MachineConfigurationReport, MachineIdentity, PolicyOverrides,
        RunMetrics, compare_baseline, freeze_source, named_invalid_runs,
        rank_machine_configurations, score_report,
    },
    config::compaction::CompactionMethod,
    config::paths::Layout,
    config::types::{
        Approval, Config, EditMode, LEAN_AUTO_MAX_WINDOW, LeanLocal, ReproFirst, SandboxMode,
    },
    runtime::tool_output::ToolOutput,
    tools::{self, Workspace},
};
use serde::Deserialize;
use serde_json::json;
use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
};
use tempfile::TempDir;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Profiles {
    #[serde(default)]
    profiles: Vec<BenchmarkProfile>,
    #[serde(default)]
    configurations: Vec<MachineConfiguration>,
    #[serde(default)]
    machine: MachineBenchmarkPolicy,
}

/// Options for `run` that name paths and flags, grouped to keep the call site readable.
pub struct RunOptions<'a> {
    pub manifest: &'a Path,
    pub baseline: Option<&'a Path>,
    pub report_path: Option<&'a Path>,
    pub profiles_path: Option<&'a Path>,
    pub checkpoint_path: Option<&'a Path>,
    pub resume: bool,
    pub share_auth: bool,
}

pub fn run(layout: &Layout, config: &Config, options: RunOptions<'_>) -> Result<()> {
    let RunOptions {
        manifest,
        baseline,
        report_path,
        profiles_path,
        checkpoint_path,
        resume,
        share_auth,
    } = options;
    ensure!(
        checkpoint_path.is_none() || profiles_path.is_none(),
        "--checkpoint currently records one configured run; select a model profile through config"
    );
    if profiles_path.is_none() {
        config.require_model()?;
    }
    let manifest = if manifest.is_absolute() {
        manifest.to_owned()
    } else {
        layout.project_root.join(manifest)
    };
    let source = fs::read_to_string(&manifest)
        .with_context(|| format!("reading benchmark suite {}", manifest.display()))?;
    let suite = BenchmarkSuite::parse_toml(&source)?;
    ensure!(
        !suite
            .cases
            .iter()
            .any(|case| case.categories.iter().any(|tag| tag == "integration"))
            || profiles_path.is_some(),
        "integration evaluation unavailable: explicit machine configuration with integration mode is required (--profiles)"
    );
    let user_home = tempfile::tempdir().context("creating isolated benchmark state")?;
    prepare_user_home(layout, config, &user_home)?;
    let executable = std::env::current_exe().context("locating dial executable")?;
    let bench_config = isolated_config(config);

    let mut regressed = false;
    // Runs that never measured a model: the report is still written, then the command fails.
    let mut invalid = Vec::new();
    let payload = if let Some(path) = profiles_path {
        ensure!(
            baseline.is_none(),
            "--baseline applies to a single report, not --profiles"
        );
        let text = fs::read_to_string(resolve_output(layout, path))?;
        let profiles: Profiles = toml::from_str(&text).context("parsing benchmark profiles")?;
        ensure!(
            !suite
                .cases
                .iter()
                .any(|case| case.categories.iter().any(|tag| tag == "integration"))
                || !profiles.configurations.is_empty(),
            "integration evaluation unavailable: explicit machine configurations are required, not legacy named profiles"
        );
        ensure!(
            profiles.profiles.is_empty() || profiles.configurations.is_empty(),
            "use profiles or configurations, not both"
        );
        if !profiles.configurations.is_empty() {
            let report = run_machine(
                MachineRunEnv {
                    layout,
                    base: config,
                    suite: &suite,
                    source: &source,
                    executable: &executable,
                    share_auth,
                    report_path: report_path
                        .map(|path| resolve_output(layout, path))
                        .as_deref(),
                },
                profiles.configurations,
                profiles.machine,
            )?;
            regressed = report.recommended_configuration.is_none();
            invalid.extend(report.invalid_runs.iter().cloned());
            json!({"machine_benchmark": report})
        } else {
            let frozen = freeze_source(&layout.project_root)?;
            let mut contracts = std::collections::BTreeMap::new();
            let mut comparison = suite.run_profiles(
                frozen.path(),
                &profiles.profiles,
                |profile, case, workspace| {
                    let mut selected = bench_config.clone();
                    ensure!(
                        selected.model_profiles.contains_key(&profile.name),
                        "unknown configured model profile {:?}",
                        profile.name
                    );
                    let configured = selected.model_profiles[&profile.name].clone();
                    if configured.provider != selected.selection().provider {
                        if configured.provider == "mlx" {
                            selected.endpoint = None;
                        } else {
                            let provider = selected
                                .providers
                                .get(&configured.provider)
                                .context("benchmark profile provider is not configured")?;
                            selected.endpoint = Some(dial::config::types::EndpointConfig {
                                headers: provider.headers.clone(),
                                base_url: provider.base_url.clone(),
                                api_key_env: provider.api_key_env.clone(),
                                allow_insecure: provider.allow_insecure,
                                protocol: provider.protocol,
                                account_id: None,
                            });
                        }
                    }
                    selected.provider = Some(configured.provider.clone());
                    selected.model = configured.model;
                    selected.model_profile = Some(profile.name.clone());
                    for ablation in &profile.ablations {
                        match ablation.as_str() {
                            "no_integrations" => {
                                selected.integrations.clear();
                                selected.mcp.clear();
                                selected.dap.clear();
                            }
                            "replace_edit" => {
                                selected.edit.mode = dial::config::types::EditMode::Replace;
                                selected
                                    .model_profiles
                                    .get_mut(&profile.name)
                                    .unwrap()
                                    .edit_mode = Some(selected.edit.mode);
                            }
                            "hashline_edit" => {
                                selected.edit.mode = dial::config::types::EditMode::Hashline;
                                selected
                                    .model_profiles
                                    .get_mut(&profile.name)
                                    .unwrap()
                                    .edit_mode = Some(selected.edit.mode);
                            }
                            _ => bail!("unknown benchmark ablation {ablation:?}"),
                        }
                    }
                    selected.validate()?;
                    if !contracts.contains_key(&profile.name) {
                        contracts.insert(
                            profile.name.clone(),
                            dial::benchmark::records::Contract::new(
                                &suite,
                                frozen.path(),
                                &serde_json::to_value(&selected)?,
                            )?,
                        );
                    }
                    let isolated = tempfile::tempdir()?;
                    prepare_user_home(layout, &selected, &isolated)?;
                    run_agent(
                        &executable,
                        isolated.path(),
                        &selected,
                        case,
                        workspace,
                        share_auth,
                    )
                },
                |check, workspace| run_command_check(&user_home, &bench_config, workspace, check),
            )?;
            for profile in &mut comparison.profiles {
                profile.report.contract = contracts.remove(&profile.profile.name);
            }
            invalid.extend(comparison.invalid_runs.iter().cloned());
            json!({"profile_comparison": comparison})
        }
    } else {
        let frozen_source = freeze_source(&layout.project_root)?;
        let contract = dial::benchmark::records::Contract::new(
            &suite,
            frozen_source.path(),
            &serde_json::to_value(&bench_config)?,
        )?;
        let mut recorder = checkpoint_path
            .map(|path| {
                let path = resolve_output(layout, path);
                if let Some(parent) = path.parent() {
                    fs::create_dir_all(parent)?;
                }
                dial::benchmark::records::Recorder::open(&path, contract.clone(), resume)
            })
            .transpose()?;
        let mut report = suite.run_recorded(
            frozen_source.path(),
            |case, workspace| {
                run_agent(
                    &executable,
                    user_home.path(),
                    &bench_config,
                    case,
                    workspace,
                    share_auth,
                )
            },
            |check, workspace| run_command_check(&user_home, &bench_config, workspace, check),
            recorder.as_mut(),
        )?;
        report.contract = Some(contract);
        invalid.extend(report.invalid_run.iter().cloned());
        let comparison = if let Some(path) = baseline {
            let bytes = fs::read(resolve_output(layout, path))?;
            let prior: serde_json::Value = serde_json::from_slice(&bytes)?;
            let prior: BenchmarkReport =
                serde_json::from_value(prior.get("report").cloned().unwrap_or(prior))?;
            if let Some(reason) = prior.invalid_reason() {
                invalid.push(format!(
                    "baseline {} is not comparable: {reason}",
                    path.display()
                ));
            }
            Some(compare_baseline(&report, &prior))
        } else {
            None
        };
        regressed = comparison.is_some_and(|c| c.regressed);
        json!({"report": report, "comparison": comparison})
    };
    let bytes = serde_json::to_vec_pretty(&payload)?;
    if let Some(path) = report_path {
        let path = resolve_output(layout, path);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        write_private(&path, &bytes)?;
        println!("{}", path.display());
    } else {
        println!("{}", String::from_utf8(bytes)?);
    }
    if !invalid.is_empty() {
        return Err(invalid_run_error(layout, &invalid, share_auth));
    }
    if regressed {
        bail!(
            "benchmark regressed or no machine configuration met the correctness/regression floor"
        );
    }
    Ok(())
}

/// Subscription sign-ins hold rotating refresh tokens, so isolated benchmark homes never copy them.
const UNCOPIED_SIGN_INS: [&str; 2] = ["anthropic-subscription.json", "chatgpt-accounts.json"];

fn invalid_run_error(layout: &Layout, reasons: &[String], share_auth: bool) -> anyhow::Error {
    let mut message = format!(
        "benchmark run is invalid; the report was still emitted but its scores are not measurements:\n  {}",
        reasons.join("\n  ")
    );
    let missing_sign_in = reasons.iter().any(|reason| {
        reason.contains("credentials are missing")
            || reason.contains("Continue with ChatGPT")
            || reason.contains("subscription sign-in")
    });
    if missing_sign_in {
        let signed_in = UNCOPIED_SIGN_INS
            .iter()
            .any(|file| dial::config::paths::auth_file(&layout.user_dir, file).is_file());
        message.push_str(match (share_auth, signed_in) {
            (false, true) => "\nhint: --isolated-auth keeps subscription sign-ins out of benchmark runs. Drop it to use existing sign-ins in place (tokens are never copied); API-key credentials work either way.",
            (true, _) => "\nhint: benchmarks use your existing subscription sign-ins; sign in again with `/providers` in dial (or `dial login`), or configure an API key or a local model.",
            (false, false) => "",
        });
    }
    anyhow::anyhow!(message)
}

/// Isolation shared by suite, profile and machine runs: no improvement, approvals, network, or user tools.
fn isolated_config(config: &Config) -> Config {
    let mut bench_config = config.clone();
    bench_config.improve.enabled = false;
    bench_config.solve.enabled = false;
    bench_config.escalation.enabled = false;
    bench_config.approval = Approval::Auto;
    bench_config.sandbox.mode = SandboxMode::Dev;
    bench_config.sandbox.allow_network = false;
    bench_config.sandbox.extra_write.clear();
    bench_config
        .integrations
        .retain(|name| matches!(name.as_str(), "ast_search" | "ast_edit"));
    bench_config.mcp.clear();
    bench_config.tools.clear();
    bench_config.subagents.clear();
    bench_config.verification.commands.clear();
    bench_config.verification.behavioral_checks.clear();
    bench_config.verification.requirements.clear();
    bench_config.verification.runners.clear();
    bench_config
}

const ASSIST_CASE_TIMEOUT_SECS: u64 = 600;

/// One single-feature variant of the shipped `dial` baseline. `enable-*` turns on a feature that
/// ships off; `ablate-*` turns off or changes a feature that ships on. Either way exactly one
/// lever differs from `dial`.
type FeatureVariant = fn(&mut AssistanceOverrides);
const ASSIST_VARIANTS: [(&str, FeatureVariant); 12] = [
    // The stable compact tool offer ships on; the ablation offers the whole catalog.
    ("ablate-compact_tools", |o| o.compact_tools = Some(false)),
    ("enable-coding_core", |o| o.coding_core = Some(true)),
    ("enable-repair_hints", |o| o.repair_hints = Some(true)),
    // 0 means unlimited: the initial tool budget is removed.
    ("ablate-initial_tool_limit", |o| {
        o.initial_tool_limit = Some(0)
    }),
    ("ablate-tool_grammar", |o| o.tool_grammar = Some(false)),
    ("ablate-reliability_gate", |o| {
        o.reliability_gate = Some(false)
    }),
    ("ablate-lean_local", |o| o.lean_local = Some(LeanLocal::Off)),
    ("ablate-local_profile", |o| o.local_profile = Some(false)),
    ("enable-local_guards", |o| o.local_guards = Some(true)),
    ("ablate-local_simple", |o| o.local_simple = Some(false)),
    ("ablate-bash_hints", |o| o.bash_hints = Some(false)),
    // Removes the structured file and search tools; the shell edits and searches instead.
    ("ablate-structured_tools", |o| o.bash_only = Some(true)),
];

/// The shipped assistance and context-economy values, read from `Config` rather than restated, so
/// the `dial` baseline cannot drift from what an untouched config runs.
fn shipped_overrides(shipped: &Config) -> (AssistanceOverrides, EfficiencyOverrides) {
    let assistance = &shipped.assistance;
    (
        AssistanceOverrides {
            enabled: Some(assistance.enabled),
            compact_tools: Some(assistance.compact_tools),
            coding_core: Some(assistance.coding_core),
            initial_tool_limit: Some(assistance.initial_tool_limit),
            tool_grammar: Some(assistance.tool_grammar),
            repair_hints: Some(assistance.repair_hints),
            syntax_guard: Some(assistance.syntax_guard),
            selective_verification: Some(assistance.selective_verification),
            edit_mode: Some(shipped.edit.mode),
            reliability_gate: Some(shipped.reliability.enabled),
            constrained_repair: Some(assistance.constrained_repair),
            lean_local: Some(assistance.lean_local),
            local_profile: Some(assistance.local.enabled),
            local_guards: Some(assistance.local.guards),
            local_simple: Some(assistance.local.simple),
            bash_only: Some(false),
            bash_hints: Some(shipped.bash_interceptor.enabled),
        },
        EfficiencyOverrides {
            compact_requests: Some(shipped.efficiency.compact_requests),
            tool_preview_bytes: Some(shipped.efficiency.tool_preview_bytes),
            history_token_cap: Some(shipped.efficiency.history_token_cap),
            compaction_enabled: Some(shipped.compaction.enabled),
            keep_recent_tokens: Some(shipped.compaction.keep_recent_tokens),
            compaction_method_order: Some(shipped.compaction.method_order.clone()),
        },
    )
}

/// `raw` turns assistance off, `dial` pins shipped defaults (not the user's config), and each
/// variant changes exactly one lever from `dial`.
fn assist_configurations(
    config: &Config,
    provider: &str,
    model: &str,
) -> Vec<MachineConfiguration> {
    let shipped = Config::default();
    let default_edit = shipped.edit.mode;
    let (dial, efficiency) = shipped_overrides(&shipped);
    let raw = AssistanceOverrides {
        enabled: Some(false),
        compact_tools: Some(false),
        coding_core: Some(false),
        initial_tool_limit: Some(0),
        tool_grammar: Some(false),
        repair_hints: Some(false),
        syntax_guard: Some(false),
        selective_verification: Some(false),
        edit_mode: Some(default_edit),
        reliability_gate: Some(false),
        constrained_repair: Some(false),
        lean_local: Some(LeanLocal::Off),
        local_profile: Some(false),
        local_guards: Some(false),
        local_simple: Some(false),
        bash_only: Some(false),
        bash_hints: Some(false),
    };
    let machine = |name: String, assistance: AssistanceOverrides| MachineConfiguration {
        name,
        provider: provider.to_owned(),
        model: model.to_owned(),
        context_window: config.context_window,
        quantization_bits: None,
        adapter: None,
        assistance,
        efficiency: efficiency.clone(),
        policy: shipped_policy(&shipped),
        integration: Default::default(),
        experimental: Default::default(),
        draft_model: None,
        num_draft_tokens: None,
        kv_bits: None,
        kv_group_size: None,
        quantized_kv_start: None,
    };
    let mut configurations = vec![
        machine("raw".into(), raw),
        machine("dial".into(), dial.clone()),
    ];
    for (name, variant) in ASSIST_VARIANTS {
        let mut overrides = dial.clone();
        variant(&mut overrides);
        configurations.push(machine(name.into(), overrides));
    }
    // `dial` already measures the shipped mode. Preserve the historical replace row name.
    for (name, mode) in [
        ("edit-hashline", EditMode::Hashline),
        ("ablate-edit_mode", EditMode::Replace),
        ("edit-apply_patch", EditMode::ApplyPatch),
    ] {
        if mode != default_edit {
            let mut variant = machine(name.into(), dial.clone());
            variant.assistance.edit_mode = Some(mode);
            configurations.push(variant);
        }
    }
    type PolicySwitch = fn(&mut PolicyOverrides);
    let policies: [(&str, PolicySwitch); 2] = [
        ("enable-strict_requirements", |p| {
            p.strict_requirements = Some(true)
        }),
        ("enable-independent_review", |p| {
            p.review_enabled = Some(true)
        }),
    ];
    for (name, enable) in policies {
        let mut variant = machine(name.into(), dial.clone());
        enable(&mut variant.policy);
        configurations.push(variant);
    }
    // Elide recoverable tool evidence before paying for a summary request.
    let mut shake_first = machine("enable-shake_before_summary".into(), dial.clone());
    shake_first.efficiency.compaction_method_order = Some(vec![
        CompactionMethod::Remote,
        CompactionMethod::Shake,
        CompactionMethod::Soft,
        CompactionMethod::Snapcompact,
        CompactionMethod::Handoff,
    ]);
    configurations.push(shake_first);
    type ExperimentSwitch = fn(&mut ExperimentalOverrides);

    // One row per experimental workflow switch, each a single change from `dial`. Switches that
    // ship on are measured by turning them off.
    let experiments: [(&str, ExperimentSwitch); 8] = [
        ("enable-fault_witness", |e| e.fault_witness = Some(true)),
        ("disable-repro_first", |e| {
            e.repro_first = Some(ReproFirst::Off)
        }),
        ("enable-repro_first_gate", |e| {
            e.repro_first = Some(ReproFirst::Gate)
        }),
        ("enable-edit_bisection", |e| e.edit_bisection_runs = Some(6)),
        ("enable-outcome_gradient", |e| {
            e.outcome_gradient_rounds = Some(3)
        }),
        ("disable-streaming_dispatch", |e| {
            e.streaming_dispatch = Some(false)
        }),
        ("enable-check_predictions", |e| {
            e.check_predictions = Some(true)
        }),
        ("enable-adaptive_output_effort", |e| {
            e.adaptive_output_effort = Some(true)
        }),
    ];
    for (name, enable) in experiments {
        let mut variant = machine(name.into(), dial.clone());
        enable(&mut variant.experimental);
        configurations.push(variant);
    }
    configurations
}

/// Machine benchmark over `raw`, `dial` and one-factor variants.
pub fn run_assist(
    layout: &Layout,
    config: &Config,
    manifest: &Path,
    report_path: Option<&Path>,
    allow_remote: bool,
    share_auth: bool,
) -> Result<()> {
    config.require_model()?;
    let manifest = if manifest.is_absolute() {
        manifest.to_owned()
    } else {
        layout.project_root.join(manifest)
    };
    let source = fs::read_to_string(&manifest)
        .with_context(|| format!("reading benchmark suite {}", manifest.display()))?;
    let suite = BenchmarkSuite::parse_toml(&source)?;
    let selection = config.selection();
    let configurations = assist_configurations(config, &selection.provider, &selection.model);
    let policy = MachineBenchmarkPolicy {
        case_timeout_secs: ASSIST_CASE_TIMEOUT_SECS,
        minimum_correctness: 0.0,
        allow_remote,
        ..MachineBenchmarkPolicy::default()
    };
    let executable = std::env::current_exe().context("locating dial executable")?;
    let report = run_machine(
        MachineRunEnv {
            layout,
            base: &isolated_config(config),
            suite: &suite,
            source: &source,
            executable: &executable,
            share_auth,
            report_path: report_path
                .map(|path| resolve_output(layout, path))
                .as_deref(),
        },
        configurations,
        policy,
    )?;
    print_assist_table(&report);
    let bytes = serde_json::to_vec_pretty(&json!({"assistance_ablation": report}))?;
    if let Some(path) = report_path {
        let path = resolve_output(layout, path);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        write_private(&path, &bytes)?;
        println!("{}", path.display());
    } else {
        println!("{}", String::from_utf8(bytes)?);
    }
    if !report.invalid_runs.is_empty() {
        return Err(invalid_run_error(layout, &report.invalid_runs, share_auth));
    }
    Ok(())
}

/// Per-configuration measurements shown in the ablation table.
struct AssistRow {
    correct_pct: f64,
    tool_errors: u64,
    malformed: u64,
    repairs: Option<u64>,
    tokens: Option<u64>,
    wall_secs: f64,
}

impl AssistRow {
    fn of(row: &MachineConfigurationReport) -> Self {
        Self {
            correct_pct: row.report.pass_rate * 100.0,
            tool_errors: row.report.total_tool_errors,
            malformed: row
                .report
                .cases
                .iter()
                .map(|case| case.metrics.tool_contract_errors)
                .sum(),
            repairs: row.repair_attempts,
            tokens: row
                .observed_prompt_tokens
                .zip(row.observed_output_tokens)
                .map(|(prompt, output)| prompt.saturating_add(output)),
            wall_secs: row.wall_time_ms as f64 / 1000.0,
        }
    }
}

fn print_assist_table(report: &MachineBenchmarkReport) {
    let opt = |value: Option<u64>| value.map_or("-".to_owned(), |v| v.to_string());
    let dial = report
        .configurations
        .iter()
        .find(|row| row.configuration.name == "dial")
        .map(AssistRow::of);
    println!(
        "assistance ablation: suite {:?}, {} cases per configuration; delta = configuration - dial",
        report.suite,
        report
            .configurations
            .first()
            .map_or(0, |row| row.report.cases.len())
    );
    println!(
        "{:<28} {:>8} {:>9} {:>10} {:>8} {:>10} {:>8} | {:>9} {:>9} {:>10} {:>8}",
        "configuration",
        "correct%",
        "tool_err",
        "malformed",
        "repairs",
        "tokens",
        "wall_s",
        "d_correct",
        "d_toolerr",
        "d_tokens",
        "d_wall_s"
    );
    // Machine reports rank configurations; the ablation reads best as raw, dial, then each ablation.
    let mut ordered: Vec<_> = report.configurations.iter().collect();
    ordered.sort_by_key(|row| match row.configuration.name.as_str() {
        "raw" => (0, ""),
        "dial" => (1, ""),
        name => (2, name),
    });
    for configuration in ordered {
        let row = AssistRow::of(configuration);
        let (d_correct, d_tool, d_tokens, d_wall) = match &dial {
            Some(base) => (
                format!("{:+.1}", row.correct_pct - base.correct_pct),
                format!("{:+}", row.tool_errors as i128 - base.tool_errors as i128),
                match (row.tokens, base.tokens) {
                    (Some(a), Some(b)) => format!("{:+}", a as i128 - b as i128),
                    _ => "-".to_owned(),
                },
                format!("{:+.1}", row.wall_secs - base.wall_secs),
            ),
            None => ("-".into(), "-".into(), "-".into(), "-".into()),
        };
        println!(
            "{:<28} {:>8.1} {:>9} {:>10} {:>8} {:>10} {:>8.1} | {:>9} {:>9} {:>10} {:>8}",
            configuration.configuration.name,
            row.correct_pct,
            row.tool_errors,
            row.malformed,
            opt(row.repairs),
            opt(row.tokens),
            row.wall_secs,
            d_correct,
            d_tool,
            d_tokens,
            d_wall
        );
    }
}

fn resolve_output(layout: &Layout, path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_owned()
    } else {
        layout.project_root.join(path)
    }
}

fn prepare_user_home(layout: &Layout, config: &Config, user_home: &TempDir) -> Result<()> {
    prepare_integration_home(layout, config, user_home, &Default::default())
}

fn prepare_integration_home(
    layout: &Layout,
    config: &Config,
    user_home: &TempDir,
    lane: &dial::benchmark::IntegrationOverrides,
) -> Result<()> {
    let isolated = integration::isolate(config, lane)?;
    write_benchmark_home(layout, &isolated, user_home)
}

fn write_benchmark_home(layout: &Layout, isolated: &Config, user_home: &TempDir) -> Result<()> {
    let contents = toml::to_string(isolated).context("serializing benchmark config")?;
    write_private(&user_home.path().join("config.toml"), contents.as_bytes())?;
    copy_private_if_present(
        &dial::llm::credential_store::api_key_path(&layout.user_dir),
        &dial::llm::credential_store::api_key_path(user_home.path()),
    )?;
    Ok(())
}

/// Strict variants need an explicit, agent-visible verification contract. Suite grader commands are
/// never copied into the child configuration or its context; `run_command_check` runs them separately
/// against the finished workspace.
fn case_contract(config: &Config, _case: &dial::benchmark::BenchmarkCase) -> Result<Config> {
    if config.verification.strict_requirements && config.verification.requirements.is_empty() {
        return Err(dial::benchmark::AgentUnavailable("strict-contract evaluation unavailable: no explicit agent-visible verification contract; suite grader commands are never supplied to the agent".into()).into());
    }
    config.validate()?;
    Ok(config.clone())
}

fn run_agent(
    executable: &Path,
    user_home: &Path,
    _config: &Config,
    case: &dial::benchmark::BenchmarkCase,
    workspace: &Path,
    share_auth: bool,
) -> Result<RunMetrics> {
    rpc::run(
        executable,
        user_home,
        case,
        workspace,
        share_auth.then_some(_config.user_dir.as_path()),
    )
}

fn run_command_check(
    user_home: &TempDir,
    config: &Config,
    workspace: &Path,
    check: &CommandCheck<'_>,
) -> Result<bool> {
    let layout = Layout::with_user_dir(workspace, user_home.path().to_owned())?;
    let ws = Workspace::new(workspace)?;
    let ws = tools::apply_sandbox_config(
        ws,
        &config.sandbox,
        Some((&layout.state_dir, &layout.user_dir)),
    )?
    .with_protected_paths(&[
        layout.state_dir.clone(),
        layout.user_dir.clone(),
        config.user_dir.clone(),
    ])
    .with_shell_config(&config.shell);
    let output: ToolOutput = tools::execute(
        &ws,
        "bash",
        &json!({"command":check.command,"timeout":120}),
        120,
    );
    let process = output
        .process_outcome()
        .context("command check did not return typed process termination")?;
    ensure!(
        process.started && !process.cancelled && !process.timed_out && process.output_complete,
        "command check has incomplete execution or capture"
    );
    let stdout = output
        .text
        .rsplit_once("\n[exit code: ")
        .map_or(output.text.as_str(), |(stdout, _)| stdout)
        .trim();
    Ok(process.exit_code == Some(check.expect_exit)
        && check
            .expect_stdout
            .is_none_or(|expected| stdout == expected.trim()))
}

fn private_file(path: &Path) -> Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    dial::platform::fs::open_owner_only(&options, path)
        .with_context(|| format!("creating {}", path.display()))
}

fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut file = private_file(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}

fn copy_private_if_present(source: &Path, target: &Path) -> Result<()> {
    match fs::read(source) {
        Ok(bytes) => write_private(target, &bytes),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error).with_context(|| format!("reading {}", source.display())),
    }
}

fn machine_identity() -> MachineIdentity {
    // A local OS query; no network discovery or hardware fitness inference.
    let hostname = dial::platform::sys::hostname().unwrap_or_else(|_| "unavailable".into());
    MachineIdentity {
        hostname,
        operating_system: std::env::consts::OS.into(),
        architecture: std::env::consts::ARCH.into(),
        logical_cpus: std::thread::available_parallelism().ok().map(usize::from),
        dial_version: env!("CARGO_PKG_VERSION").into(),
    }
}

fn bounded_json(path: &Path) -> Result<serde_json::Value> {
    use std::io::Read;
    let mut bytes = Vec::new();
    File::open(path)
        .with_context(|| format!("opening {}", path.display()))?
        .take(1024 * 1024 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= 1024 * 1024,
        "model/adapter metadata exceeds 1 MiB"
    );
    serde_json::from_slice(&bytes).with_context(|| format!("parsing {}", path.display()))
}

/// Applies per-configuration ablation switches on top of the user's config; unset fields keep it.
fn apply_assistance(config: &mut Config, overrides: &AssistanceOverrides) {
    if let Some(value) = overrides.enabled {
        config.assistance.enabled = value;
    }
    if let Some(value) = overrides.compact_tools {
        config.assistance.compact_tools = value;
    }
    if let Some(value) = overrides.coding_core {
        config.assistance.coding_core = value;
    }
    if let Some(value) = overrides.initial_tool_limit {
        config.assistance.initial_tool_limit = value;
    }
    if let Some(value) = overrides.tool_grammar {
        config.assistance.tool_grammar = value;
    }
    if let Some(value) = overrides.repair_hints {
        config.assistance.repair_hints = value;
    }
    if let Some(value) = overrides.syntax_guard {
        config.assistance.syntax_guard = value;
    }
    if let Some(value) = overrides.selective_verification {
        config.assistance.selective_verification = value;
    }
    if let Some(mode) = overrides.edit_mode {
        config.edit.mode = mode;
        config.harness.edit_mode = Some(mode);
        config.edit_mode_override = Some(mode);
    }
    if let Some(value) = overrides.reliability_gate {
        config.reliability.enabled = value;
    }
    if let Some(value) = overrides.constrained_repair {
        config.assistance.constrained_repair = value;
    }
    if let Some(value) = overrides.lean_local {
        config.assistance.lean_local = value;
    }
    if let Some(value) = overrides.local_profile {
        config.assistance.local.enabled = value;
    }
    if let Some(value) = overrides.local_guards {
        config.assistance.local.guards = value;
    }
    if let Some(value) = overrides.local_simple {
        config.assistance.local.simple = value;
    }
    if let Some(enabled) = overrides.bash_hints
        && config.bash_interceptor.mode
            == dial::config::tools::bash_interceptor::InterceptMode::Hint
    {
        config.bash_interceptor.enabled = enabled;
    }
    if let Some(bash_only) = overrides.bash_only {
        config.harness.tools = if bash_only {
            dial::config::tools::BASH_ONLY
                .iter()
                .map(|tool| (*tool).to_owned())
                .collect()
        } else {
            dial::config::tools::default_tools()
        };
    }
}

/// Applies per-configuration context-economy overrides on top of the user's config; unset fields keep it.
fn apply_efficiency(config: &mut Config, overrides: &EfficiencyOverrides) {
    if let Some(compact) = overrides.compact_requests {
        config.efficiency.compact_requests = compact;
    }
    if let Some(bytes) = overrides.tool_preview_bytes {
        config.efficiency.tool_preview_bytes = bytes;
    }
    if let Some(cap) = overrides.history_token_cap {
        config.efficiency.history_token_cap = cap;
    }
    if let Some(enabled) = overrides.compaction_enabled {
        config.compaction.enabled = enabled;
    }
    if let Some(tokens) = overrides.keep_recent_tokens {
        config.compaction.keep_recent_tokens = tokens;
    }
    if let Some(order) = &overrides.compaction_method_order {
        config.compaction.method_order = order.clone();
    }
}

/// Applies per-configuration experimental switches on top of the user's config; unset fields keep it.
fn apply_experimental(config: &mut Config, overrides: &ExperimentalOverrides) {
    let experimental = &mut config.experimental;
    if let Some(value) = overrides.fault_witness {
        experimental.fault_witness = value;
    }
    if let Some(value) = overrides.repro_first {
        experimental.repro_first = value;
    }
    if let Some(value) = overrides.edit_bisection_runs {
        experimental.edit_bisection_runs = value;
    }
    if let Some(value) = overrides.outcome_gradient_rounds {
        experimental.outcome_gradient_rounds = value;
    }
    if let Some(value) = overrides.streaming_dispatch {
        experimental.streaming_dispatch = value;
    }
    if let Some(value) = overrides.check_predictions {
        experimental.check_predictions = value;
    }
    if let Some(value) = overrides.adaptive_output_effort {
        experimental.adaptive_output_effort = value;
    }
}

/// Use the shared config serializer/validator as the authority for policy semantics. This overlay
/// also keeps the benchmark independent of the concrete review type's module location.
fn apply_policy(config: &mut Config, overrides: &PolicyOverrides) -> Result<()> {
    overrides.validate()?;
    let mut value = serde_json::to_value(&config.verification)?;
    let verification = value
        .as_object_mut()
        .context("verification config object")?;
    if let Some(strict) = overrides.strict_requirements {
        verification.insert("strict_requirements".into(), json!(strict));
    }
    if overrides.review_enabled.is_some()
        || overrides.review_min_changed_files.is_some()
        || overrides.review_sensitive_paths.is_some()
        || overrides.review_max_rounds.is_some()
    {
        let review = verification.entry("review").or_insert_with(|| json!({}));
        let review = review.as_object_mut().context("review config object")?;
        for (key, value) in [
            ("enabled", overrides.review_enabled.map(|v| json!(v))),
            (
                "min_changed_files",
                overrides.review_min_changed_files.map(|v| json!(v)),
            ),
            (
                "sensitive_paths",
                overrides.review_sensitive_paths.as_ref().map(|v| json!(v)),
            ),
            ("max_rounds", overrides.review_max_rounds.map(|v| json!(v))),
        ] {
            if let Some(value) = value {
                review.insert(key.into(), value);
            }
        }
    }
    config.verification =
        serde_json::from_value(value).context("applying benchmark policy overrides")?;
    Ok(())
}

fn shipped_policy(config: &Config) -> PolicyOverrides {
    let v = serde_json::to_value(&config.verification).expect("serializable config");
    PolicyOverrides {
        strict_requirements: Some(v["strict_requirements"].as_bool().unwrap_or(false)),
        review_enabled: Some(v["review"]["enabled"].as_bool().unwrap_or(false)),
        review_min_changed_files: Some(
            v["review"]["min_changed_files"].as_u64().unwrap_or(4) as usize
        ),
        review_sensitive_paths: Some(
            serde_json::from_value(v["review"]["sensitive_paths"].clone()).unwrap_or_default(),
        ),
        review_max_rounds: Some(v["review"]["max_rounds"].as_u64().unwrap_or(1) as u8),
    }
}

/// Per-configuration MLX runtime overrides; unset fields keep the user's `local_runtime`.
fn apply_local_runtime(
    config: &mut Config,
    requested: &MachineConfiguration,
) -> anyhow::Result<()> {
    let overridden = requested.draft_model.is_some()
        || requested.num_draft_tokens.is_some()
        || requested.kv_bits.is_some()
        || requested.kv_group_size.is_some()
        || requested.quantized_kv_start.is_some();
    anyhow::ensure!(
        !overridden || requested.provider == "mlx",
        "configuration {} sets local runtime overrides; they apply only to the mlx provider",
        requested.name
    );
    if let Some(draft) = &requested.draft_model {
        config.local_runtime.draft_model = Some(draft.clone());
    }
    if let Some(value) = requested.num_draft_tokens {
        config.local_runtime.num_draft_tokens = Some(value);
    }
    if let Some(value) = requested.kv_bits {
        config.local_runtime.kv_bits = Some(value);
    }
    if let Some(value) = requested.kv_group_size {
        config.local_runtime.kv_group_size = Some(value);
    }
    if let Some(value) = requested.quantized_kv_start {
        config.local_runtime.quantized_kv_start = Some(value);
    }
    config.local_runtime.validate()
}

/// Effective feature values recorded per configuration so reports are self-describing.
fn assistance_settings(config: &Config) -> serde_json::Value {
    json!({
        "enabled": config.assistance.enabled,
        "compact_tools": config.assistance.compact_tools,
        "coding_core": config.assistance.coding_core,
        "initial_tool_limit": config.assistance.initial_tool_limit,
        "tool_grammar": config.assistance.tool_grammar,
        "repair_hints": config.assistance.repair_hints,
        "syntax_guard": config.assistance.syntax_guard,
        "selective_verification": config.assistance.selective_verification,
        "edit_mode": config.edit.mode,
        "reliability_gate": config.reliability.enabled,
        "constrained_repair": config.assistance.constrained_repair,
        "lean_local": config.assistance.lean_local,
        "local_profile": config.assistance.local.enabled,
        "local_guards": config.assistance.local.guards,
        "local_simple": config.assistance.local.simple,
        "bash_only": config.harness.tools == dial::config::tools::BASH_ONLY,
        "bash_hints": config.bash_interceptor.enabled && config.bash_interceptor.mode == dial::config::tools::bash_interceptor::InterceptMode::Hint,
        "bash_interceptor_mode": config.bash_interceptor.mode,
        "bash_interceptor_enabled": config.bash_interceptor.enabled,
        "lean_local_within_auto_window": config.context_window <= LEAN_AUTO_MAX_WINDOW,
    })
}

/// Effective context-economy values recorded per configuration, after overrides and defaults.
fn efficiency_settings(config: &Config) -> serde_json::Value {
    json!({
        "compact_requests": config.efficiency.compact_requests,
        "tool_preview_bytes": config.efficiency.tool_preview_bytes,
        "history_token_cap": config.efficiency.history_token_cap,
        "compaction_enabled": config.compaction.enabled,
        "keep_recent_tokens": config.compaction.keep_recent_tokens,
        "compaction_method_order": config.compaction.method_order,
    })
}

fn select_configuration(
    layout: &Layout,
    base: &Config,
    requested: &mut MachineConfiguration,
    policy: &MachineBenchmarkPolicy,
) -> Result<(Config, serde_json::Value)> {
    let mut selected = integration::isolate(base, &requested.integration)?;
    selected.model_profile = None;
    selected.model_profiles.clear();
    selected.model_roles.clear();
    selected.provider = Some(requested.provider.clone());
    selected.model = requested.model.clone();
    selected.context_window = requested.context_window;
    selected.worker_timeout_secs = policy.case_timeout_secs;
    selected.harness.max_steps = selected.harness.capped_steps(24);
    apply_assistance(&mut selected, &requested.assistance);
    apply_efficiency(&mut selected, &requested.efficiency);
    apply_experimental(&mut selected, &requested.experimental);
    apply_policy(&mut selected, &requested.policy)?;
    apply_local_runtime(&mut selected, requested)?;
    let mut quantization = serde_json::Value::Null;
    let mut adapter_metadata = serde_json::Value::Null;
    if requested.provider == "mlx" {
        selected.endpoint = None;
        // Never download or guess a model from its name during a machine benchmark.
        let model = fs::canonicalize(resolve_output(layout, Path::new(&requested.model)))
            .context("machine benchmark requires an existing local model directory")?;
        ensure!(
            model.is_dir(),
            "machine benchmark model must be a directory"
        );
        let metadata = bounded_json(&model.join("config.json"))?;
        quantization = metadata
            .get("quantization")
            .or_else(|| metadata.get("quantization_config"))
            .cloned()
            .unwrap_or_default();
        if let Some(bits) = requested.quantization_bits {
            ensure!(
                quantization["bits"].as_u64() == Some(u64::from(bits)),
                "requested quantization_bits do not match local model metadata"
            );
        }
        if let Some(path) = &requested.adapter {
            let adapter = fs::canonicalize(resolve_output(layout, path))
                .context("resolving benchmark adapter")?;
            ensure!(
                adapter.is_dir() && adapter.join("adapters.safetensors").is_file(),
                "benchmark adapter needs adapters.safetensors"
            );
            adapter_metadata = bounded_json(&adapter.join("adapter_config.json"))?;
            let identity = adapter_metadata
                .get("model")
                .or_else(|| adapter_metadata.get("model_name_or_path"))
                .and_then(serde_json::Value::as_str)
                .context("adapter metadata must declare model or model_name_or_path")?;
            let matches = identity == requested.model
                || fs::canonicalize(resolve_output(layout, Path::new(identity)))
                    .is_ok_and(|path| path == model);
            ensure!(
                matches,
                "adapter base model does not match benchmark configuration"
            );
            requested.adapter = Some(adapter);
        }
        requested.model = model.to_string_lossy().into_owned();
        selected.model = requested.model.clone();
    } else {
        ensure!(
            requested.adapter.is_none() && requested.quantization_bits.is_none(),
            "adapter and quantization_bits require a local MLX model with verifiable metadata; endpoint model IDs may name already-quantized variants"
        );
        // A named provider entry wins; otherwise the active session's own endpoint serves its provider,
        // so `--ablate-assistance` works with a plain `[endpoint]` configuration.
        let endpoint = match selected.providers.get(&requested.provider) {
            Some(provider) => dial::config::types::EndpointConfig {
                headers: provider.headers.clone(),
                base_url: provider.base_url.clone(),
                api_key_env: provider.api_key_env.clone(),
                allow_insecure: provider.allow_insecure,
                protocol: provider.protocol,
                account_id: None,
            },
            None if base.provider.as_deref() == Some(requested.provider.as_str()) => base
                .endpoint
                .clone()
                .context("machine benchmark provider is not configured")?,
            None => anyhow::bail!("machine benchmark provider is not configured"),
        };
        dial::llm::provider::endpoint_url(&endpoint.base_url, endpoint.allow_insecure)?;
        let uri: ureq::http::Uri = endpoint.base_url.parse()?;
        let loopback = uri.host().is_some_and(dial::llm::is_loopback_host);
        ensure!(
            policy.allow_remote || loopback,
            "remote benchmark inference requires [machine] allow_remote = true"
        );
        selected.endpoint = Some(endpoint);
    }
    if selected.verification.review.enabled == Some(true) {
        selected.escalation.allow_remote = policy.allow_remote;
    }
    integration::configure_review(&mut selected);
    selected.validate()?;
    let mut settings = json!({
        "context_window": selected.context_window,
        "context_window_semantics": "configured harness budget; runtime may cap to loaded model context",
        "endpoint": selected.endpoint.as_ref().map(|endpoint| &endpoint.base_url),
        "quantization_metadata": quantization,
        "adapter_metadata": adapter_metadata,
        "max_steps": selected.harness.max_steps,
        "max_tokens": selected.harness.max_tokens,
        "temperature": selected.harness.temperature,
        "verification": selected.verification,
        "case_timeout_secs": policy.case_timeout_secs,
        "tool_network_allowed": selected.sandbox.allow_network,
        "integration": requested.integration,
        "automatic_improvement": false,
        "model_roles": if selected.verification.review.enabled == Some(true) { "coach:selected_model_only" } else { "disabled" },
        "assistance": assistance_settings(&selected),
        "efficiency": efficiency_settings(&selected),
        "experimental": selected.experimental,
        "policy_contract_version": 1,
        "policy": shipped_policy(&selected),
        "policy_sha256": dial_core::sha256_hex(serde_json::to_vec(&shipped_policy(&selected))?),
        "case_requirement_mapping": "none_grader_independent_v2",
        "local_runtime": selected.local_runtime,
    });
    // Off by default, so reports produced without the guard keep their contract identity.
    if policy.case_inactivity_secs != 0 {
        settings["case_inactivity_secs"] = json!(policy.case_inactivity_secs);
    }
    Ok((selected, settings))
}

/// Everything a machine benchmark run reads besides its configurations and policy.
struct MachineRunEnv<'a> {
    layout: &'a Layout,
    base: &'a Config,
    suite: &'a BenchmarkSuite,
    source: &'a str,
    executable: &'a Path,
    share_auth: bool,
    report_path: Option<&'a Path>,
}

fn run_machine(
    env: MachineRunEnv<'_>,
    mut configurations: Vec<MachineConfiguration>,
    policy: MachineBenchmarkPolicy,
) -> Result<MachineBenchmarkReport> {
    let MachineRunEnv {
        layout,
        base,
        suite,
        source,
        executable,
        share_auth,
        report_path,
    } = env;
    policy.validate(suite, &configurations)?;
    // Preflight every entry before inference. Misspellings must not become failed task scores.
    let selected = configurations
        .iter_mut()
        .map(|configuration| select_configuration(layout, base, configuration, &policy))
        .collect::<Result<Vec<_>>>()?;
    let baseline_configuration = configurations[0].name.clone();
    // All configurations and repetitions see exactly one snapshot of the source tree.
    let snapshot = freeze_source(&layout.project_root)?;
    let mut progress = report_path
        .map(|path| {
            progress::Progress::open(
                path,
                &suite.name,
                configurations.len() * policy.repetitions * suite.cases.len(),
            )
        })
        .transpose()?;
    let mut reports = Vec::with_capacity(configurations.len());
    for (configuration, (selected, settings)) in configurations.into_iter().zip(selected) {
        let contract = dial::benchmark::records::Contract::new(
            suite,
            snapshot.path(),
            &json!({"config": selected, "integration": configuration.integration, "policy_contract_version": 1}),
        )?;
        if let Some(progress) = progress.as_mut() {
            progress.configuration(&configuration.name, &contract)?;
        }
        let started = std::time::Instant::now();
        let mut cases = Vec::with_capacity(suite.cases.len() * policy.repetitions);
        for repetition in 0..policy.repetitions {
            let check_home = tempfile::tempdir()?;
            prepare_user_home(layout, &selected, &check_home)?;
            let report = suite.run_observed(
                snapshot.path(),
                |case, workspace| {
                    // No session, provenance memory, adapter state, or learned configuration leaks
                    // from another case. The executable/python paths still reference the installation.
                    let home = tempfile::tempdir()?;
                    let expected = match configuration.integration.mode {
                        dial::benchmark::IntegrationMode::Core => "core",
                        dial::benchmark::IntegrationMode::Mcp => "mcp",
                        dial::benchmark::IntegrationMode::Browser => "browser",
                        dial::benchmark::IntegrationMode::Delegation => "delegation",
                        dial::benchmark::IntegrationMode::ManagedShell => "managed_shell",
                    };
                    if case.categories.iter().any(|tag| tag == "integration")
                        && (expected == "core" || !case.categories.iter().any(|tag| tag == expected)) {
                        return Err(dial::benchmark::AgentUnavailable("integration unavailable: case requires its explicit matching integration mode".into()).into());
                    }
                    integration::prerequisite(&selected, &configuration.integration, &layout.project_root)?;
                    let child = case_contract(&integration::isolate(&selected, &configuration.integration)?, case)?;
                    write_benchmark_home(layout, &child, &home)?;
                    rpc::run_configured(
                        executable,
                        home.path(),
                        case,
                        workspace,
                        rpc::CaseLimits {
                            wall_secs: policy.case_timeout_secs,
                            inactivity_secs: policy.case_inactivity_secs,
                        },
                        configuration.adapter.as_deref(),
                        share_auth.then_some(layout.user_dir.as_path()),
                    )
                },
                |check, workspace| run_command_check(&check_home, &isolated_config(&selected), workspace, check),
                None,
                |result| {
                    if let Some(progress) = progress.as_mut() {
                        progress.case(&configuration.name, repetition, result)?;
                    }
                    Ok(())
                },
            )?;
            cases.extend(report.cases.into_iter().map(|mut case| {
                case.id = format!("{repetition}:{}", case.id);
                case
            }));
        }
        let wall_time_ms = started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
        let mut aggregate = score_report(&suite.name, cases);
        aggregate.contract = Some(contract);
        reports.push(MachineConfigurationReport::measured(
            configuration,
            settings,
            aggregate,
            wall_time_ms,
        ));
    }
    if let Some(progress) = progress.as_mut() {
        progress.finish()?;
    }
    let recommended_configuration = rank_machine_configurations(&mut reports, &policy)?;
    let invalid_runs = named_invalid_runs(
        reports
            .iter()
            .map(|report| (report.configuration.name.as_str(), &report.report)),
    );
    Ok(MachineBenchmarkReport {
        machine: machine_identity(),
        suite: suite.name.clone(),
        suite_sha256: dial_core::sha256_hex(source.as_bytes()),
        measured_at_unix_secs: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_secs(),
        policy,
        baseline_configuration,
        recommended_configuration,
        configurations: reports,
        invalid_runs,
    })
}

#[cfg(test)]
mod tests;
