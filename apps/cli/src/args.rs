use crate::cmd;
use clap::builder::Styles;
use clap::builder::styling::{AnsiColor, Effects};
use clap::{Parser, Subcommand};
use dial::cli::help_heading as section;
use dial::repl::OutputFormat;
use std::path::PathBuf;

/// Help colours follow the TUI's default accent (green headings, cyan literals). Clap drops them
/// for pipes and `NO_COLOR`.
const HELP_STYLES: Styles = Styles::styled()
    .header(AnsiColor::Green.on_default().effects(Effects::BOLD))
    .usage(AnsiColor::Green.on_default().effects(Effects::BOLD))
    .literal(AnsiColor::Cyan.on_default().effects(Effects::BOLD))
    .placeholder(AnsiColor::Cyan.on_default())
    .valid(AnsiColor::Green.on_default())
    .invalid(AnsiColor::Yellow.on_default().effects(Effects::BOLD))
    .error(AnsiColor::Red.on_default().effects(Effects::BOLD));

/// Task-first examples shown under `dial --help`, so the common entry points are visible before
/// the full flag reference.
fn root_after_help() -> String {
    let h = HELP_STYLES.get_header();
    let l = HELP_STYLES.get_literal();
    let examples = [
        ("dial", "Open the interactive terminal UI"),
        (
            "dial \"fix the failing test\"",
            "Start a session with this request",
        ),
        ("dial -c", "Continue the latest session in this project"),
        (
            "dial -p \"summarize README.md\"",
            "Answer once, print the result and exit",
        ),
        (
            "dial sessions",
            "List recent sessions (resume one with dial -r <id>)",
        ),
        (
            "dial setup -m <model>",
            "Prepare a local model and save it as the default",
        ),
        (
            "dial doctor",
            "Check optional capabilities and how to install them",
        ),
    ];
    let width = examples.iter().map(|(cmd, _)| cmd.len()).max().unwrap_or(0);
    let mut out = format!("{h}Examples:{h:#}\n");
    for (cmd, what) in examples {
        out.push_str(&format!("  {l}{cmd:<width$}{l:#}  {what}\n"));
    }
    out.push_str(&format!(
        "\n{h}Print mode exit codes:{h:#} 0 completed · 1 error (execution, provider or configuration)\n  \
         · 2 incomplete, blocked, needs input, no answer or interrupted · 3 tool approval denied.\n  \
         Approve named tools with {l}--allow write,bash{l:#}; {l}--yes{l:#} approves every tool.\n\
         --output-schema FILE: an answer that still fails the schema after its corrections exits 2.\n\
         \nInside the TUI, press {l}/{l:#} for commands or {l}/help{l:#} for the action palette."
    ));
    out
}

/// The subcommand a lone prompt word was probably meant to be. Sending `dial sesions` to the
/// model would start a whole agent turn for a typo, so a single bare word within one edit (two
/// for longer words) of a subcommand or alias is refused. `dial -- <word>` still sends it.
pub(crate) fn mistyped_subcommand<S: AsRef<std::ffi::OsStr>>(
    cli: &Cli,
    raw_args: impl IntoIterator<Item = S>,
) -> Option<String> {
    use clap::CommandFactory;
    let [word] = cli.prompt.as_slice() else {
        return None;
    };
    let len = word.chars().count();
    if cli.command.is_some()
        || cli.print
        || len < 4
        || !word.chars().all(|c| c.is_ascii_lowercase() || c == '-')
        || raw_args.into_iter().any(|arg| arg.as_ref() == "--")
    {
        return None;
    }
    let limit = if len <= 5 { 1 } else { 2 };
    let command = Cli::command();
    command
        .get_subcommands()
        .flat_map(|sub| {
            std::iter::once(sub.get_name())
                .chain(sub.get_all_aliases())
                .map(move |candidate| (edit_distance(word, candidate), sub.get_name()))
        })
        .filter(|&(distance, _)| distance <= limit)
        .min_by_key(|&(distance, _)| distance)
        .map(|(_, name)| name.to_owned())
}

/// Clap's own "unrecognized subcommand" error, with the suggestion and the way to send the word
/// as a request instead.
pub(crate) fn mistyped_subcommand_error(word: &str, suggestion: &str) -> clap::Error {
    use clap::CommandFactory;
    use clap::error::{ContextKind, ContextValue, ErrorKind};
    let mut command = Cli::command();
    let usage = command.render_usage();
    let mut error = clap::Error::new(ErrorKind::InvalidSubcommand).with_cmd(&command);
    error.insert(
        ContextKind::InvalidSubcommand,
        ContextValue::String(word.to_owned()),
    );
    error.insert(
        ContextKind::SuggestedSubcommand,
        ContextValue::String(suggestion.to_owned()),
    );
    error.insert(
        ContextKind::Suggested,
        ContextValue::StyledStrs(vec![
            format!("to send '{word}' to the model as a request, use 'dial -- {word}'").into(),
        ]),
    );
    error.insert(ContextKind::Usage, ContextValue::StyledStr(usage));
    error
}

/// Optimal-string-alignment distance: Levenshtein plus adjacent transpositions (`modles`).
fn edit_distance(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut rows = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for (i, row) in rows.iter_mut().enumerate() {
        row[0] = i;
    }
    for (j, cell) in rows[0].iter_mut().enumerate() {
        *cell = j;
    }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            let mut best = (rows[i - 1][j] + 1)
                .min(rows[i][j - 1] + 1)
                .min(rows[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                best = best.min(rows[i - 2][j - 2] + 1);
            }
            rows[i][j] = best;
        }
    }
    rows[a.len()][b.len()]
}

#[derive(Subcommand)]
pub(crate) enum OmniCommand {
    /// Download d1-Omni-2B Q8_0 and its multimodal projector into the llama.cpp cache.
    Install,
    /// Serve the installed model offline in the foreground on loopback.
    Start,
    /// Send a synthetic text decision to the local server (may wake a sleeping model).
    Check,
}

#[derive(Subcommand)]
pub(crate) enum LayaCommand {
    /// Retired. Use `dial omni install` instead; checkpoints cannot be imported.
    Install {
        #[arg(long)]
        checkpoint: Option<PathBuf>,
    },
    /// Retired. Use `dial omni start` instead.
    Start,
    /// Retired. Use `dial omni check` instead.
    Status,
}

#[derive(Subcommand)]
pub(crate) enum AuthCommand {
    /// Manage the stored accounts of an OAuth provider (the id shown in /providers).
    Accounts {
        /// Provider id, for example `anthropic` or `openai`.
        provider: String,
        #[command(subcommand)]
        action: Option<AccountCommand>,
    },
    /// Sign out all locally stored accounts for one provider after interactive confirmation.
    Logout {
        /// Provider whose saved sign-in should be removed.
        provider: String,
    },
    /// Choose an API-key endpoint from the saved inventory; never accepts a key as an argument.
    Key {
        #[command(subcommand)]
        action: KeyCommand,
    },
}

#[derive(Subcommand)]
pub(crate) enum KeyCommand {
    /// Enter or replace the saved key without echo or a network request.
    Set,
    /// Remove one saved key without changing provider sign-ins.
    Remove,
}

#[derive(Subcommand)]
pub(crate) enum AccountCommand {
    /// List accounts; the active one is marked `*`. Also the default when no action is given.
    List {
        /// Print the accounts as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Make a stored account the active one.
    Select {
        /// Account key shown by `list`.
        key: String,
    },
    /// Remove one stored account.
    Remove {
        /// Account key shown by `list`.
        key: String,
    },
    /// Choose and confirm a stored account without putting its key on the command line.
    Choose {
        /// Remove the selected account instead of making it active.
        #[arg(long)]
        remove: bool,
    },
    /// Choose a saved ChatGPT account and sign in again as that account.
    Reauthenticate,
}

#[derive(Parser)]
#[command(
    version = dial::build_info::VERSION,
    about = "A local-first coding agent with optional gated learning",
    styles = HELP_STYLES,
    after_help = root_after_help(),
)]
pub(crate) struct Cli {
    #[command(subcommand)]
    pub(crate) command: Option<Command>,
    /// Message to send (starts a one-shot run with --print, otherwise an interactive session that opens with it).
    pub(crate) prompt: Vec<String>,
    /// Run non-interactively: answer once, print the result, exit.
    #[arg(short, long, help_heading = section::RUN)]
    pub(crate) print: bool,
    /// Stdout format for a non-interactive turn: text, one JSON result, or JSON events.
    #[arg(long, value_enum, default_value = "text", help_heading = section::RUN)]
    pub(crate) output_format: OutputFormat,
    /// Pre-approve these named tools in print mode (comma-separated); does not override readonly.
    #[arg(long, value_delimiter = ',', help_heading = section::RUN)]
    pub(crate) allow: Vec<String>,
    /// Print mode: the final answer must be JSON that validates against this JSON Schema file. A
    /// rejected answer gets bounded correction turns; the validated JSON becomes the answer.
    #[arg(long, value_name = "FILE", help_heading = section::RUN)]
    pub(crate) output_schema: Option<std::path::PathBuf>,
    /// Print mode: also write the final answer to FILE, atomically. No answer leaves FILE untouched.
    #[arg(short = 'o', long = "output-last-message", value_name = "FILE", help_heading = section::RUN)]
    pub(crate) output_last_message: Option<std::path::PathBuf>,
    /// Attach a PNG, JPEG, GIF or WebP image to the print turn (repeatable; vision models only).
    /// Pass `-` to read the image bytes from stdin (format detected by magic bytes; stdin is then
    /// not read as prompt text).
    #[arg(long = "image", value_name = "PATH", help_heading = section::RUN)]
    pub(crate) images: Vec<std::path::PathBuf>,
    /// Continue the most recent session in this project.
    #[arg(short = 'c', long = "continue", conflicts_with_all = ["resume", "no_session"], help_heading = section::SESSIONS)]
    pub(crate) continue_session: bool,
    /// Resume a session by id prefix (latest when no id is given). `dial sessions` lists ids.
    #[arg(short, long, alias = "session", num_args = 0..=1, default_missing_value = "", conflicts_with = "no_session", help_heading = section::SESSIONS)]
    pub(crate) resume: Option<String>,
    /// Restore interrupted workers of the session being continued, leaving the editor unsubmitted.
    /// Without a resume prefix this continues the most recent session in this project.
    #[arg(long, conflicts_with_all = ["print", "mode", "no_session"], help_heading = section::SESSIONS)]
    pub(crate) restore: bool,
    /// Do not write the session to disk.
    #[arg(long, help_heading = section::SESSIONS)]
    pub(crate) no_session: bool,
    /// Work in this directory instead of the current one.
    #[arg(short = 'C', long = "dir", alias = "cwd", global = true)]
    pub(crate) dir: Option<PathBuf>,
    /// Model: an MLX model id or local path (or the model name on an --endpoint).
    #[arg(short, long, global = true, help_heading = section::MODEL)]
    pub(crate) model: Option<String>,
    /// Select an explicitly configured model capability/reasoning profile.
    #[arg(long, global = true, help_heading = section::MODEL)]
    pub(crate) profile: Option<String>,
    /// Use an OpenAI-compatible server (LM Studio, Ollama, llama.cpp, hosted API) at this base URL.
    #[arg(long, global = true, help_heading = section::MODEL)]
    pub(crate) endpoint: Option<String>,
    /// Environment variable holding the endpoint's API key.
    #[arg(long, global = true, help_heading = section::MODEL)]
    pub(crate) api_key_env: Option<String>,
    /// Tool approval: ask (before every edit and command), write (destructive or
    /// outside-the-project actions ask), auto (never asks), readonly, or yolo (also runs tool
    /// calls recovered from model text unasked; explicit only, never reached by Shift+Tab).
    #[arg(long, global = true, help_heading = section::SAFETY, value_parser = clap::builder::PossibleValuesParser::new(dial::config::types::Approval::NAMES.iter().copied()))]
    pub(crate) approval: Option<String>,
    /// Approve every tool call (same as --approval auto; also accepted as --yolo / --auto-approve).
    #[arg(short = 'y', long, global = true, aliases = ["auto-approve", "yolo"], help_heading = section::SAFETY)]
    pub(crate) yes: bool,
    /// Compatibility alias for --approval (`yolo` here means auto, as it always has).
    #[arg(long = "approval-mode", global = true, value_name = "MODE", help_heading = section::SAFETY, value_parser = clap::builder::PossibleValuesParser::new(dial::cli::cli_modes::APPROVAL_ALIASES.iter().map(|&(alias, _)| alias)))]
    pub(crate) approval_mode: Option<String>,
    /// Print mode (text): also write the model's reasoning to stdout before the answer.
    #[arg(long, global = true, help_heading = section::RUN)]
    pub(crate) print_thoughts: bool,
    /// Shell isolation: dev (default: writes only the project, hides secrets), strict (workspace
    /// only, no network) or off.
    #[arg(long, global = true, help_heading = section::SAFETY, value_parser = ["off", "dev", "strict"])]
    pub(crate) sandbox: Option<String>,
    /// Preferred grammar shown for the edit tool; other edit grammars are still accepted.
    #[arg(long, global = true, help_heading = section::CONTEXT, value_parser = ["apply_patch", "hashline", "patch", "replace"])]
    pub(crate) edit_mode: Option<String>,
    /// Automatic context policy when the window fills.
    #[arg(long, global = true, help_heading = section::CONTEXT, value_parser = ["context-full", "handoff", "shake", "snapcompact", "off"])]
    pub(crate) compaction_strategy: Option<String>,
    /// Fixed automatic compaction trigger; use auto to clear the saved token trigger.
    #[arg(long, global = true, help_heading = section::CONTEXT)]
    pub(crate) compaction_threshold_tokens: Option<String>,
    /// Positive context/output reserve; use auto to clear the saved reserve.
    #[arg(long, global = true, help_heading = section::CONTEXT)]
    pub(crate) compaction_reserve_tokens: Option<String>,
    #[command(flatten)]
    pub(crate) model_flags: dial::cli::model_flags::ModelFlags,
    #[command(flatten)]
    pub(crate) tool_flags: dial::cli::tool_flags::ToolFlagArgs,
    #[command(flatten)]
    pub(crate) mode_args: dial::cli::mode_flags::ModeArgs,
    #[command(flatten)]
    pub(crate) session_flags: dial::cli::session_flags::SessionFlagArgs,
    /// Show build revision, build-time dirty state, target and actual executable path, then exit.
    #[arg(long, global = true, help_heading = section::PROTOCOL)]
    pub(crate) build_info: bool,
    /// Protocol mode: text | json | rpc | rpc-ui | acp (overrides --output-format and the default path).
    #[arg(long, global = true, value_name = "MODE", help_heading = section::PROTOCOL)]
    pub(crate) mode: Option<String>,
    /// RPC only: run without a UI surface (requires `dial rpc`, --mode rpc or --mode rpc-ui).
    #[arg(long, global = true, help_heading = section::PROTOCOL)]
    pub(crate) no_ui: bool,
}

impl Cli {
    pub(crate) fn interactive_chat(&self) -> bool {
        use std::io::IsTerminal;
        !self.print
            && self.output_format == OutputFormat::Text
            && std::io::stdin().is_terminal()
            && std::io::stdout().is_terminal()
    }
}

#[derive(Subcommand)]
pub(crate) enum SteeringCommand {
    Status {
        #[arg(long)]
        json: bool,
    },
    Extract {
        #[arg(long)]
        pairs: PathBuf,
        #[arg(long)]
        layer: usize,
        #[arg(long)]
        adapter: Option<PathBuf>,
    },
    Evaluate {
        #[arg(long)]
        cases: PathBuf,
        #[arg(long)]
        adapter: Option<PathBuf>,
        /// Evaluate a pending import (see `steering import`) instead of the active vector.
        #[arg(long)]
        pending: Option<String>,
    },
    /// Export the local steering vector as a verified, portable pack.
    Export {
        #[arg(long)]
        out: PathBuf,
    },
    /// Import a steering pack as a pending vector. The active vector is never touched.
    Import {
        pack: PathBuf,
        /// Overwrite an existing pending import with the same name.
        #[arg(long)]
        replace: bool,
    },
    /// Make a locally evaluated pending vector the active one.
    Promote {
        name: String,
        /// Replace the currently active steering vector.
        #[arg(long)]
        replace: bool,
    },
}

/// Weight inspection and evaluation-gated weight edits of the configured local MLX model.
#[derive(Subcommand)]
pub(crate) enum WeightsCommand {
    /// Show the stored result of every inspection and any running job.
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Checkpoint layout and parameter counts from safetensors headers (no model load).
    Map {
        #[arg(long)]
        json: bool,
    },
    /// Read stored structural explanations and usage observations; optionally refresh headers.
    Knowledge {
        #[arg(long)]
        refresh: bool,
        #[arg(long)]
        json: bool,
    },
    /// Probe the model with built-in text and record what each layer, attention head and neuron does.
    Analyze {
        #[arg(long)]
        json: bool,
        /// Model that writes and rates the part explanations: @self (the analyzed model, default)
        /// or a configured model such as provider/model. Asked for in a terminal when omitted.
        #[arg(long)]
        explainer: Option<String>,
    },
    /// Measure effects of temporary layer-output ablations; never writes model weights.
    Investigate {
        /// Optional JSON conversations ending in reference assistant answers (default: built-in probes).
        #[arg(long)]
        cases: Option<PathBuf>,
        /// Zero-based layers to test; default: up to four spread across the decoder.
        #[arg(long, value_delimiter = ',')]
        layers: Vec<u64>,
        /// Maximum single-case forward passes, including baseline and restoration checks.
        #[arg(long, default_value_t = 24)]
        budget: u64,
        #[arg(long)]
        json: bool,
    },
    /// Diagnose why a local MLX model looped or wandered on a captured loop or trace file.
    DiagnoseLoop {
        /// Path to a `<state>/loops/*.json` capture or a `dial_server.py` `trace-*.json` file.
        #[arg(long)]
        loop_file: PathBuf,
        /// Tokens in the wandering window to inspect/attribute (prefix is frozen in KV cache).
        #[arg(long, default_value_t = 512)]
        window: u64,
        /// Top attributed heads/neurons/experts to list per kind.
        #[arg(long, default_value_t = 15)]
        top: u64,
        /// Optional KV quantization bits (2, 3, 4, 6, 8) to A/B compare against FP16 KV.
        #[arg(long)]
        compare_kv_bits: Option<u8>,
        /// Optional JSON array of neutral/productive reasoning conversations to subtract.
        #[arg(long)]
        neutral: Option<PathBuf>,
        /// Skip backward pivot-margin attribution (forward-only mode for low-memory runs).
        #[arg(long)]
        no_attribute: bool,
        #[arg(long)]
        json: bool,
    },
    /// Give the model a goal in plain words; it runs the whole weight-editing loop itself.
    Improve {
        /// What to change, e.g. "stop endless repetition in long lists".
        #[arg(required = true, num_args = 1..)]
        goal: Vec<String>,
    },
    /// Per-tensor and per-layer weight statistics (no forward pass).
    Stats {
        /// Measure only tensors whose name starts with this prefix.
        #[arg(long)]
        prefix: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Per-layer activation contrast for matched response pairs.
    Activations {
        /// JSON array of {positive, negative} message lists sharing a prompt (1–64 pairs).
        #[arg(long)]
        pairs: PathBuf,
        #[arg(long)]
        adapter: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Answer-loss change with each layer skipped, or each head of one layer removed.
    Trace {
        /// JSON array of {messages} ending in the assistant answer to score (1–16 cases).
        #[arg(long)]
        cases: PathBuf,
        /// Remove each attention head of this zero-based layer instead of skipping layers.
        #[arg(long)]
        heads: Option<u64>,
        /// Comma-separated zero-based layers to skip (default: all).
        #[arg(long, value_delimiter = ',', conflicts_with = "heads")]
        layers: Vec<u64>,
        #[arg(long)]
        adapter: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Create an experiment with a forward-pass budget, or show an existing one.
    Experiment {
        name: String,
        /// Create the experiment with this many model runs (1–256).
        #[arg(long)]
        budget: Option<u64>,
        #[arg(long)]
        json: bool,
    },
    /// Greedy answers per case: tokens, token-limit hits, repetition and response checks.
    Generate {
        /// Experiment charged one model run.
        #[arg(long)]
        experiment: String,
        /// JSON array of {messages, required?, forbidden?} ending in a user turn (1–32 cases).
        #[arg(long)]
        cases: PathBuf,
        /// Token limit per answer (default 512).
        #[arg(long)]
        max_tokens: Option<u64>,
        /// Show the last N characters of each answer (0–400).
        #[arg(long)]
        tail: Option<u64>,
        #[arg(long)]
        adapter: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Measure and save a per-layer direction between unwanted and wanted answers.
    Direction {
        /// Name of the saved direction.
        name: String,
        /// Experiment charged one model run.
        #[arg(long)]
        experiment: String,
        /// JSON array of {messages} ending in a wanted assistant answer.
        #[arg(long)]
        positive: PathBuf,
        /// JSON array of {messages} ending in an unwanted assistant answer. Optional with
        /// `--span-last`: the span is then contrasted with the rest of each positive answer.
        #[arg(long, required_unless_present = "span_last")]
        negative: Option<PathBuf>,
        /// Measure MLP outputs (`mlp`, default) or the residual stream (`residual`).
        #[arg(long)]
        site: Option<String>,
        /// Measure only the last N answer tokens before `--span-before`.
        #[arg(long)]
        span_last: Option<u64>,
        /// Anchor of the span: `answer_end` (default) or `think_end` (the end-of-thinking marker).
        #[arg(long, requires = "span_last")]
        span_before: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Score an edit in memory at one or more strengths, without writing a model copy.
    Try {
        /// Experiment charged one model run.
        #[arg(long)]
        experiment: String,
        /// JSON array of {messages} ending in the assistant answer the edit should change.
        #[arg(long)]
        cases: PathBuf,
        /// JSON array of ordinary {messages} answers the edit must not disturb (up to 8).
        #[arg(long)]
        neutral: Option<PathBuf>,
        /// Comma-separated edit strengths in (0, 2] (up to 5; default 1).
        #[arg(long, value_delimiter = ',')]
        doses: Vec<f64>,
        /// `add` writes the direction into the MLP writers instead of projecting it out.
        #[arg(long, conflicts_with = "changes")]
        method: Option<String>,
        /// Direction to project out or add.
        #[arg(long, required_unless_present = "changes", conflicts_with = "changes")]
        direction: Option<String>,
        /// Comma-separated zero-based layers to edit (1–16).
        #[arg(long, value_delimiter = ',', required_unless_present = "changes")]
        layers: Vec<u64>,
        /// Scale tensors, heads or neurons directly: JSON array of changes.
        #[arg(long)]
        changes: Option<PathBuf>,
        #[arg(long)]
        columns: Option<u64>,
        #[arg(long)]
        alpha: Option<f64>,
        /// Accept a quantized edit whose requantization error exceeds half the edit.
        #[arg(long)]
        allow_noisy: bool,
        #[arg(long)]
        json: bool,
    },
    /// Rank attention heads and MLP neurons by how strongly they support the given answers.
    Attribute {
        /// Experiment charged one model run.
        #[arg(long)]
        experiment: String,
        /// JSON array of {messages} ending in the (unwanted) assistant answer to explain.
        #[arg(long)]
        cases: PathBuf,
        /// JSON array of {messages} ending in the wanted answer; ranks components by the difference.
        #[arg(long)]
        wanted: Option<PathBuf>,
        /// JSON array of {messages} ending in ordinary answers the components should not matter for.
        #[arg(long)]
        neutral: Option<PathBuf>,
        /// Score every answer token (`answer`, default) or only tokens that repeat an earlier 3-token sequence (`repeats`).
        #[arg(long)]
        focus: Option<String>,
        /// Components listed per kind (1–100, default 20).
        #[arg(long)]
        top: Option<u64>,
        #[arg(long)]
        json: bool,
    },
    /// Write a new model copy with a direction projected out of chosen layers' MLP outputs, or with exact tensors scaled.
    Edit {
        /// Name of the edited copy.
        name: String,
        /// Experiment the edit belongs to (the direction's, when one is used).
        #[arg(long)]
        experiment: String,
        /// `add` writes the direction into the MLP writers instead of projecting it out.
        #[arg(long, conflicts_with_all = ["changes", "bundle"])]
        method: Option<String>,
        /// Direction to project out or add.
        #[arg(long, required_unless_present_any = ["changes", "bundle"], conflicts_with_all = ["changes", "bundle"])]
        direction: Option<String>,
        /// Comma-separated zero-based layers to edit (1–16).
        #[arg(long, value_delimiter = ',', required_unless_present_any = ["changes", "bundle"])]
        layers: Vec<u64>,
        /// Fold a steering bundle (from `dial steering`) into the weights instead: its path.
        #[arg(long, conflicts_with = "changes", requires_all = ["data", "strength"])]
        bundle: Option<PathBuf>,
        /// Steering: the records the bundle was measured on.
        #[arg(long)]
        data: Option<PathBuf>,
        /// Steering: strength to fold in.
        #[arg(long)]
        strength: Option<f64>,
        /// Scale exact tensors directly: JSON array of {tensor, scale, rows?, columns?}.
        #[arg(long)]
        changes: Option<PathBuf>,
        /// Output-projection columns edited per writer (project_out; default 64).
        #[arg(long)]
        columns: Option<u64>,
        /// project_out: fraction of the direction removed, in (0, 2] (default 1). add: strength
        /// relative to each writer's mean output size (default 0.1).
        #[arg(long)]
        alpha: Option<f64>,
        /// Accept a quantized edit whose requantization error exceeds half the edit.
        #[arg(long)]
        allow_noisy: bool,
        #[arg(long)]
        json: bool,
    },
    /// Compare an edited copy with its base on held-out cases the experiment never saw.
    Evaluate {
        /// The edited copy.
        edit: String,
        /// JSON array of {messages, required?, forbidden?} ending in a user turn (8–32 cases).
        #[arg(long)]
        cases: PathBuf,
        /// Token limit per answer (default 512).
        #[arg(long)]
        max_tokens: Option<u64>,
        #[arg(long)]
        json: bool,
    },
    /// Make an edited copy that passed its evaluation this project's model.
    Promote { edit: String },
    /// Restore the base model of the promoted edit.
    Revert,
    /// Serve the loopback dashboard and open it in the browser.
    Open {
        /// Port on 127.0.0.1 (default: an ephemeral port).
        #[arg(long, default_value_t = 0)]
        port: u16,
    },
    /// List kept weights runs, newest first.
    History {
        /// Only runs of this operation (for example `analyze` or `evaluate`).
        #[arg(long)]
        op: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Show the full result of a kept run.
    Show {
        /// Run id from `dial weights history`.
        id: String,
        #[arg(long)]
        json: bool,
    },
    /// Compare two kept `analyze` runs layer by layer (for example base and edited copy).
    Compare {
        before: String,
        after: String,
        #[arg(long)]
        json: bool,
    },
    /// Remove all but the newest kept runs.
    Prune {
        /// Runs to keep.
        #[arg(long, default_value_t = 50)]
        keep: usize,
    },
    /// Sum 2–4 edited copies of one experiment into a new edited copy (evaluate it before promoting).
    Combine {
        /// Name of the combined copy.
        name: String,
        /// Comma-separated edits to sum.
        #[arg(long, value_delimiter = ',', required = true)]
        edits: Vec<String>,
        /// Accept a combination whose requantization error exceeds half the summed edits.
        #[arg(long)]
        allow_noisy: bool,
        #[arg(long)]
        json: bool,
    },
    /// Build generation cases from a past session's user turns (for generate or evaluate).
    Cases {
        /// Session id or unique prefix (`dial sessions`).
        #[arg(long)]
        session: String,
        /// Newest user turns kept (1–32).
        #[arg(long, default_value_t = 16)]
        limit: usize,
        /// Earlier messages kept before each turn.
        #[arg(long, default_value_t = 4)]
        context: usize,
        /// Write the cases here instead of printing them.
        #[arg(long)]
        output: Option<PathBuf>,
    },
    /// Suggest the next step of the weight-editing loop from what has been run so far.
    Next,
}

#[derive(Subcommand)]
pub(crate) enum ReliabilityCommand {
    /// Inspect saved capability results without inference.
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Measure tool contracts through the selected backend using disposable fixtures.
    Check {
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
pub(crate) enum Command {
    // Declaration order is `dial --help` order: everyday work first, then integrations,
    // inspection and maintenance, and the learning/experimental tooling last.
    /// Chat via stdin without Dial transcript, memory, tools or usage stats. Hosted providers still receive the conversation.
    Private,
    /// Delegate to the optional external `dial-learn` plugin (LoRA, steering, curriculum, weights).
    #[command(trailing_var_arg = true, allow_hyphen_values = true)]
    Learn {
        /// Arguments forwarded directly to the `dial-learn` plugin binary.
        args: Vec<String>,
    },
    /// Run or inspect the shared local `diald` daemon (warm pools & multi-client writer leases).
    Serve {
        /// Seconds of zero attached clients before an idle daemon shuts down.
        #[arg(long)]
        idle_timeout: Option<u64>,
        /// Print current daemon status and compatibility.
        #[arg(long)]
        status: bool,
        /// Stop a running daemon and clear its lockfile.
        #[arg(long, conflicts_with = "status")]
        stop: bool,
        /// Print status or lifecycle output as JSON.
        #[arg(long)]
        json: bool,
    },
    /// List recent sessions in this project; export, rename, pack or unpack one.
    #[command(alias = "session")]
    Sessions {
        /// Include sessions from every project.
        #[arg(long, global = true)]
        all: bool,
        #[command(subcommand)]
        action: Option<SessionCommand>,
    },
    /// Prepare a local MLX or GGUF model with -m and save it only after verification.
    Setup,
    /// Explicit paid native API batches (never runs automatically).
    ProviderBatch(dial::cli::provider_batches::Args),
    /// Review changes read-only, like /review in the TUI: --uncommitted (default), --base, --commit or a prompt.
    Review(dial::cli::review::Args),
    /// List and inspect models; `recommend` checks which local models fit in memory.
    Models(dial::cli::config_models::ModelsArgs),
    /// Show, read, or change Dial configuration.
    Config(dial::cli::config_models::ConfigArgs),
    /// Check optional capabilities (language servers, voice, memory, MCP helpers) and fix them.
    ///
    /// `--fix <id>` previews the install; add `--yes` to run it.
    Doctor {
        /// Capability to set up, e.g. `bun`.
        #[arg(long)]
        fix: Option<String>,
        /// Run the install after previewing it (a `-y/--yes` typed before `doctor` counts too).
        #[arg(short = 'y', long, requires = "fix")]
        yes: bool,
        /// List every optional capability that is not installed, with its setup command.
        #[arg(long, conflicts_with = "fix")]
        all: bool,
        /// Print the capability and memory report as JSON.
        #[arg(long, conflicts_with = "fix")]
        json: bool,
    },
    /// Sign in to an OAuth or subscription provider, or list sign-in providers.
    Login {
        /// Provider id (for example `anthropic`, `openai`, `github-copilot`); omit to list providers.
        provider: Option<String>,
        /// Print the provider list as JSON (only when no provider is given).
        #[arg(long, conflicts_with = "provider")]
        json: bool,
    },
    /// Manage saved provider sign-ins, accounts and API keys.
    Auth {
        #[command(subcommand)]
        action: AuthCommand,
    },
    /// Generate a commit message for the working tree and commit it.
    #[command(trailing_var_arg = true, allow_hyphen_values = true)]
    Commit {
        /// Same flags as `/commit`: --push, --dry-run, --no-changelog, -c <context>, -m <model>.
        #[arg(num_args = 0.., allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Share the latest session (or a selected session) through an encrypted upload endpoint.
    Share {
        /// Session id or unique prefix (default: the latest session).
        id: Option<String>,
        /// Upload server URL (default: `share.server_url`, else `DIAL_SHARE_SERVER`).
        #[arg(long)]
        endpoint: Option<String>,
        /// Create a secret GitHub gist through `gh` instead of using an upload server.
        #[arg(long, conflicts_with = "endpoint")]
        gist: bool,
        /// Diagnostic: share the whole journal, including abandoned branches and internal records,
        /// instead of the active branch.
        #[arg(long)]
        whole_journal: bool,
        /// Emit machine-readable JSON (`{"url": ..., "notes": [...]}`).
        #[arg(long)]
        json: bool,
    },
    /// Search the web from the command line.
    #[command(alias = "q", alias = "web-search")]
    Search(dial::cli::search::SearchArgs),
    /// Query language-server status and navigation without a model or startup authority.
    Lsp(dial::cli::lsp::LspArgs),
    /// View and continue a running session in this project without forking it.
    Attach {
        /// Session id prefix to attach to (`dial sessions` lists ids).
        session: String,
    },
    /// Follow live edits, diagnostics and screenshots in another pane.
    Watch(dial::cli::watch::WatchArgs),
    /// Run a foreground command and expose bounded output to approved monitors by name.
    Run(dial::cli::run::RunArgs),
    /// Recurring or file-triggered prompt runs for this project.
    Schedule {
        #[command(subcommand)]
        action: ScheduleCommand,
    },
    /// Install skill packages from Git or registries, or import SKILL.md folders from other tools.
    Skills {
        #[command(subcommand)]
        action: SkillCommand,
    },
    /// Verify and install the latest signed release, or a specified release version.
    Update {
        /// Version number or v-prefixed release tag (defaults to latest).
        #[arg(long, conflicts_with = "check")]
        version: Option<String>,
        /// Only report whether a newer release exists; installs nothing.
        #[arg(long)]
        check: bool,
        /// With --check: print the result as one JSON object.
        #[arg(long, requires = "check")]
        json: bool,
    },
    /// Generate shell completions from the live command and argument definitions.
    Completions {
        /// Shell to generate completions for.
        #[arg(value_enum)]
        shell: clap_complete::Shell,
    },
    /// JSON-lines agent control on stdio.
    Rpc {
        /// Configure provider credentials over stdio without creating a chat.
        #[arg(long, conflicts_with = "session_id")]
        provider_admin: bool,
        /// Generate text over stdio without a session, tools or project settings.
        #[arg(long, conflicts_with_all = ["session_id", "provider_admin", "dir"])]
        text_generation: bool,
        /// Start on one exact saved session.
        #[arg(long, value_name = "ID")]
        session_id: Option<String>,
    },
    /// ACP v1 editor integration over stdio JSON-RPC 2.0 (one launched project).
    Acp,
    /// Install the Chrome extension, run the browser relay, or check its connection.
    BrowserRelay(dial::cli::browser_relay::BrowserRelayArgs),
    /// Run a local WebSocket collaboration relay.
    Relay {
        /// Address and port to listen on.
        #[arg(long, default_value = "127.0.0.1:7331")]
        bind: std::net::SocketAddr,
    },
    /// Inspect aggregate model/tool usage, or serve a loopback dashboard.
    Stats {
        /// Print the report as JSON.
        #[arg(long)]
        json: bool,
        /// Serve the dashboard on a loopback port instead of printing.
        #[arg(long)]
        serve: bool,
        /// Dashboard port for --serve (default: `stats.port`).
        #[arg(long)]
        port: Option<u16>,
        /// Look-back window: 24h, 7d, 2w, … or all.
        #[arg(long, default_value = "all")]
        range: String,
    },
    /// List and manage background processes.
    Ps(dial::cli::ps::PsArgs),
    /// Image commands: status, doctor, probe, purge.
    #[command(visible_alias = "img")]
    Images(dial::cli::images::ImagesArgs),
    /// Inspect saved project understanding without loading a model or refreshing the index.
    Understanding {
        /// Use architecture for the architecture view, or filter findings, paths and outlines.
        query: Option<String>,
        /// Export every matching entry as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Inspect project experience, reusable recipes and observed utility without loading a model.
    Experience {
        /// Print the report as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Record or list human feedback tied to immutable artifact content.
    Annotate(dial::cli::annotate::AnnotateArgs),
    /// Developer and research tools: benchmarks, learning, MLX weights, diagnostics.
    ///
    /// Benchmarks, the gated self-improvement loop, MLX weights and steering, Omni, policy and
    /// reliability inspection, stream rules, session anonymizing and garbage collection.
    Dev {
        #[command(subcommand)]
        command: DevCommand,
    },
    /// The `dev` commands also parse at the top level (`dial weights …`) so existing scripts keep
    /// working; [`command`] hides them from the root help and completions.
    #[command(flatten)]
    Developer(DevCommand),
}

impl Command {
    /// `dial dev <cmd>` and the hidden top-level `dial <cmd>` are the same command; dispatch sees
    /// only [`Command::Developer`].
    pub(crate) fn normalized(self) -> Self {
        match self {
            Command::Dev { command } => Command::Developer(command),
            other => other,
        }
    }
}

/// The root command for parsing, help and completions: the top-level copies of the `dev`
/// subcommands are hidden, so `dial --help` lists everyday commands and the `dev` group.
/// Global options that belong to a help section (model, permissions, …) still parse after a
/// subcommand but are hidden from its `--help`, which then shows only what that command takes.
pub(crate) fn command() -> clap::Command {
    use clap::{CommandFactory, Subcommand};
    let names: Vec<String> = DevCommand::augment_subcommands(clap::Command::new("dev"))
        .get_subcommands()
        .map(|sub| sub.get_name().to_owned())
        .collect();
    let root = names.iter().fold(Cli::command(), |root, name| {
        root.mut_subcommand(name, |sub| sub.hide(true))
    });
    let sectioned: Vec<clap::Arg> = root
        .get_arguments()
        .filter(|arg| arg.is_global_set() && arg.get_help_heading().is_some())
        .map(|arg| arg.clone().hide(true))
        .collect();
    let subcommands: Vec<String> = root
        .get_subcommands()
        .map(|sub| sub.get_name().to_owned())
        .collect();
    subcommands.iter().fold(root, |root, name| {
        root.mut_subcommand(name, |sub| {
            let mut sub = with_sectioned_globals(sub, &sectioned);
            if sub.get_after_help().is_none() {
                sub = sub.after_help(
                    "See `dial --help` for global options. Run and session options only apply where supported.",
                );
            }
            sub
        })
    })
}

/// Adds hidden copies of the sectioned global options to `sub` and, recursively, its
/// subcommands. A command whose own description names one (`--yes`) keeps it visible.
/// A subcommand's own argument with the same id wins, as clap's propagation does.
fn with_sectioned_globals(mut sub: clap::Command, sectioned: &[clap::Arg]) -> clap::Command {
    let about = [sub.get_about(), sub.get_long_about()]
        .into_iter()
        .flatten()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    for arg in sectioned {
        if sub.get_arguments().any(|own| own.get_id() == arg.get_id()) {
            continue;
        }
        let named = arg
            .get_long()
            .is_some_and(|long| mentions_flag(&about, long));
        sub = sub.arg(arg.clone().hide(!named));
    }
    let nested: Vec<String> = sub
        .get_subcommands()
        .map(|nested| nested.get_name().to_owned())
        .collect();
    nested.iter().fold(sub, |sub, name| {
        sub.mut_subcommand(name, |nested| with_sectioned_globals(nested, sectioned))
    })
}

/// `text` names `--long` as a whole flag (not as a prefix of a longer one).
fn mentions_flag(text: &str, long: &str) -> bool {
    let flag = format!("--{long}");
    text.match_indices(&flag).any(|(at, _)| {
        !text[at + flag.len()..].starts_with(|c: char| c.is_ascii_alphanumeric() || c == '-')
    })
}

/// `dial --help` lists commands by what they are for, not as one long column. Every visible
/// command appears exactly once: one missing from these groups lands under "More commands".
const COMMAND_GROUPS: &[(&str, &[&str])] = &[
    (
        "Everyday commands",
        &[
            "sessions", "review", "commit", "models", "config", "setup", "doctor", "update",
        ],
    ),
    (
        "Share and automate",
        &[
            "share", "search", "watch", "run", "schedule", "skills", "stats", "ps", "images",
        ],
    ),
    (
        "Sign-in and integrations",
        &[
            "login",
            "auth",
            "private",
            "provider-batch",
            "rpc",
            "acp",
            "browser-relay",
            "relay",
            "completions",
        ],
    ),
    (
        "Inspect and research",
        &["understanding", "experience", "annotate", "dev", "help"],
    ),
];

/// The visible root commands as grouped help text, from their live descriptions.
fn grouped_commands(root: &clap::Command) -> String {
    let h = HELP_STYLES.get_header();
    let l = HELP_STYLES.get_literal();
    let visible: Vec<(&str, String)> = root
        .get_subcommands()
        .filter(|sub| !sub.is_hide_set())
        .map(|sub| {
            let about = sub.get_about().map(ToString::to_string).unwrap_or_default();
            let first = about
                .lines()
                .next()
                .unwrap_or_default()
                .trim_end_matches('.');
            (sub.get_name(), first.to_owned())
        })
        .chain(std::iter::once((
            "help",
            "Print this message or the help of the given subcommand(s)".to_owned(),
        )))
        .collect();
    let width = visible
        .iter()
        .map(|(name, _)| name.len())
        .max()
        .unwrap_or(0);
    let mut groups: Vec<(&str, Vec<&(&str, String)>)> = COMMAND_GROUPS
        .iter()
        .map(|(title, names)| {
            let rows = names
                .iter()
                .filter_map(|name| visible.iter().find(|(n, _)| n == name))
                .collect();
            (*title, rows)
        })
        .collect();
    let rest: Vec<_> = visible
        .iter()
        .filter(|(name, _)| !COMMAND_GROUPS.iter().any(|(_, names)| names.contains(name)))
        .collect();
    groups.push(("More commands", rest));
    let mut out = String::new();
    for (title, rows) in groups.into_iter().filter(|(_, rows)| !rows.is_empty()) {
        out.push_str(&format!("{h}{title}:{h:#}\n"));
        for (name, about) in rows {
            out.push_str(&format!("  {l}{name:<width$}{l:#}  {about}\n"));
        }
        out.push('\n');
    }
    // Braces would read as template tags.
    out.replace('{', "{{").replace('}', "}}")
}

/// [`command`] with the grouped command list for `--help`. Completions keep [`command`], where
/// the commands stay visible to the generator.
pub(crate) fn help_command() -> clap::Command {
    let root = command();
    let grouped = grouped_commands(&root);
    let names: Vec<String> = root
        .get_subcommands()
        .map(|sub| sub.get_name().to_owned())
        .collect();
    names
        .iter()
        .fold(root, |root, name| root.mut_subcommand(name, |sub| sub.hide(true)))
        .disable_help_subcommand(true)
        .override_usage("dial [OPTIONS] [PROMPT]... [COMMAND]")
        .help_template(format!(
            "{{before-help}}{{about-with-newline}}\n{{usage-heading}} {{usage}}\n\n{grouped}{{all-args}}{{after-help}}"
        ))
}

/// `dial help [command…]` reads as `dial [command…] --help`; the grouped help replaces clap's
/// generated `help` subcommand, which would otherwise be the only entry under "Commands:".
fn help_spelling(mut args: Vec<std::ffi::OsString>) -> Vec<std::ffi::OsString> {
    if args.get(1).is_some_and(|arg| arg == "help") {
        args.remove(1);
        args.push("--help".into());
    }
    args
}

/// Parse the process arguments through [`help_command`], exiting with clap's message on error.
/// [`crate::dispatch::real_main`] folds `dev` into [`Command::Developer`].
pub(crate) fn parse(argv: Vec<std::ffi::OsString>) -> (Cli, clap::ArgMatches) {
    use clap::FromArgMatches;
    let matches = help_command().get_matches_from(help_spelling(argv));
    let cli = Cli::from_arg_matches(&matches)
        .unwrap_or_else(|error| error.format(&mut help_command()).exit());
    (cli, matches)
}

pub(crate) fn parse_print_launch(
    argv: Vec<std::ffi::OsString>,
) -> anyhow::Result<(Cli, clap::ArgMatches)> {
    use clap::FromArgMatches;
    let matches = help_command().try_get_matches_from(help_spelling(argv))?;
    let cli = Cli::from_arg_matches(&matches)?;
    Ok((cli, matches))
}

/// Prepare private bootstrap arguments without duplicating a root prompt that will be sent via
/// RPC. Only remove raw arguments when reparsing proves that no launch option or subcommand
/// changed. In particular, the same spelling can be both a free-text argument and a flag value.
pub(crate) fn print_launch_argv(
    argv: &[std::ffi::OsString],
    matches: &clap::ArgMatches,
    prompt: &[String],
) -> Vec<std::ffi::OsString> {
    let arguments = argv.iter().skip(1);
    let base = || std::iter::once(std::ffi::OsString::from("dial"));
    if matches.subcommand().is_none() && !prompt.is_empty() {
        let words: std::collections::HashSet<&str> = prompt.iter().map(String::as_str).collect();
        let reduced: Vec<_> = base()
            .chain(
                arguments
                    .clone()
                    .filter(|arg| !arg.to_str().is_some_and(|s| words.contains(s)))
                    .cloned(),
            )
            .collect();
        if let Ok(after) = help_command().try_get_matches_from(&reduced)
            && after.subcommand().is_none()
            && !after.contains_id("prompt")
            && same_print_options(matches, &after)
        {
            return reduced;
        }
    }
    base().chain(arguments.cloned()).collect()
}

fn same_print_options(before: &clap::ArgMatches, after: &clap::ArgMatches) -> bool {
    before
        .ids()
        .chain(after.ids())
        .filter(|id| id.as_str() != "prompt")
        .all(|id| {
            let id = id.as_str();
            before.value_source(id) == after.value_source(id)
                && before.get_raw(id).zip(after.get_raw(id)).map_or(
                    !before.contains_id(id) && !after.contains_id(id),
                    |(before, after)| before.eq(after),
                )
        })
}

#[derive(Subcommand)]
pub(crate) enum DevCommand {
    /// Run a reproducible coding benchmark suite in isolated project copies.
    #[command(alias = "bench")]
    Benchmark {
        /// Suite TOML. Optional with --ablate-assistance (defaults to examples/benchmarks/efficiency.toml).
        manifest: Option<PathBuf>,
        #[arg(long)]
        baseline: Option<PathBuf>,
        #[arg(long)]
        report: Option<PathBuf>,
        /// TOML file with [[profiles]] names selecting configured model profiles and ablations.
        #[arg(long)]
        profiles: Option<PathBuf>,
        /// Durable case checkpoint file for a single configured run.
        #[arg(long)]
        checkpoint: Option<PathBuf>,
        /// Resume only if task, source, configuration and executable fingerprints still match.
        #[arg(long, requires = "checkpoint")]
        resume: bool,
        /// Accepted for compatibility: benchmarks already use existing subscription sign-ins.
        #[arg(long, hide = true, conflicts_with = "isolated_auth")]
        share_auth: bool,
        /// Keep subscription sign-ins (ChatGPT, Claude) out of the run; only API keys and local
        /// models work. By default the original store is used in place, never copied.
        #[arg(long)]
        isolated_auth: bool,
        /// Measure raw (assistance off), dial (shipped defaults) and one ablation per assistance feature.
        #[arg(long)]
        ablate_assistance: bool,
        /// Permit remote inference endpoints for --ablate-assistance runs.
        #[arg(long)]
        allow_remote: bool,
    },
    /// Run the deterministic, model-free edit-grammar benchmark (exits 1 on any wrong result).
    EditBench(dial::cli::edit_bench::EditBenchArgs),
    /// The gated self-improvement loop (evaluation suites, harvesting, LoRA training, rollback).
    #[command(subcommand)]
    Improve(cmd::improve::Cmd),
    /// Extract, evaluate or inspect experimental local MLX activation steering.
    Steering {
        #[command(subcommand)]
        action: SteeringCommand,
    },
    /// Inspect the local MLX model's weights and activations (read-only), with a dashboard.
    Weights {
        #[command(subcommand)]
        action: WeightsCommand,
    },
    /// Install, start or check the local d1-Omni-2B decision model (requires llama.cpp).
    Omni {
        #[command(subcommand)]
        action: OmniCommand,
    },
    /// Migration guidance for the retired Laya runtime.
    #[command(hide = true)]
    Laya {
        #[command(subcommand)]
        action: LayaCommand,
    },
    /// Inspect adaptive controls, or preview a task policy without loading a model.
    Policy {
        prompt: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Inspect tool reliability or run a bounded backend capability check.
    Reliability {
        #[command(subcommand)]
        action: ReliabilityCommand,
    },
    /// List the stream rules this workspace loads, or test which ones a sample output fires.
    Rules(dial::cli::rules::RulesArgs),
    /// Write an anonymized copy of a session (redacted content, metadata kept).
    Anonymize(dial::cli::anonymize::AnonymizeArgs),
    /// Sweep stale blobs, archives, and WAL state (dry run unless --apply).
    Gc(dial::cli::gc::GcArgs),
}
#[derive(Subcommand)]
pub(crate) enum ScheduleCommand {
    /// Add a schedule. Runs are read-only unless --yes (everything) or --allow (named tools) is given.
    Add {
        /// Prompt each run sends (quote it).
        prompt: String,
        /// Repeat at this interval: 30s, 15m, 2h, 1d (minimum 30s).
        #[arg(long)]
        every: Option<String>,
        /// Run when files matching this glob change (repeatable), e.g. 'src/**/*.rs'.
        #[arg(long)]
        watch: Vec<String>,
        /// Run at this local time of day (repeatable or comma-separated): 08:00, 8am, 18:30.
        #[arg(long, value_delimiter = ',')]
        at: Vec<String>,
        /// Limit --at to these days: weekdays, weekends, mon-fri or mon,wed,fri (default every day).
        #[arg(long)]
        days: Vec<String>,
        /// Tools approved for unattended runs (comma-separated), e.g. read,edit.
        #[arg(long, value_delimiter = ',')]
        allow: Vec<String>,
        /// Name for the schedule (default s1, s2, …).
        #[arg(long)]
        id: Option<String>,
    },
    /// List schedules and when they last ran.
    List,
    /// Delete a schedule.
    Remove {
        /// Schedule id (see `dial schedule list`).
        id: String,
    },
    /// Print a schedule's run log.
    Log {
        /// Schedule id (see `dial schedule list`).
        id: String,
    },
    /// Run the scheduler in the foreground until interrupted (--once runs due entries and exits).
    Run {
        /// Run the entries that are due now, then exit.
        #[arg(long)]
        once: bool,
        /// Internal receipt for the exact reviewed read-only definitions.
        #[arg(long, requires = "once", hide = true)]
        readonly_review: Option<String>,
    },
}

#[derive(Subcommand)]
pub(crate) enum SkillCommand {
    /// List installed skills, enablement and locations.
    List,
    /// Browse compatible skills in common local harness directories (does not import).
    Sources,
    /// Enable an installed skill (project override by default).
    Enable {
        /// Skill name, as shown by `dial skills list`.
        name: String,
        /// Apply to every project (the user settings) instead of this project.
        #[arg(long)]
        user: bool,
    },
    /// Disable a skill without deleting it (project override by default).
    Disable {
        /// Skill name, as shown by `dial skills list`.
        name: String,
        /// Apply to every project (the user settings) instead of this project.
        #[arg(long)]
        user: bool,
    },
    /// Copy one skill directory or a directory containing skills. Never executes bundled scripts.
    Import {
        /// A skill directory (with SKILL.md) or a directory of skills.
        source: PathBuf,
        /// Import into the user skills, available in every project.
        #[arg(long)]
        user: bool,
        /// Show what would be imported without copying anything.
        #[arg(long)]
        dry_run: bool,
        /// Update previously imported, locally unchanged skills from the same source.
        #[arg(long)]
        update: bool,
    },
    /// Install a skill package from a Git URL (`url[@ref][#path]`) or a configured registry (`<registry>/<skill>[@ref]`).
    Install {
        /// `url[@ref][#path]` or `<registry>/<skill>[@ref]`.
        spec: String,
        /// Install for every project (the user skills) instead of this project.
        #[arg(long)]
        user: bool,
    },
    /// Update one installed package, or all of them, to the latest commit of its locked source.
    Update {
        /// Package to update (default: every installed package).
        name: Option<String>,
    },
    /// Remove an installed skill package and its stored files.
    Remove {
        /// Package name, as shown by `dial skills installed`.
        name: String,
    },
    /// List installed skill packages and where they came from.
    Installed,
    /// Search the configured skill registries (no query lists everything).
    Search {
        /// Words to search for.
        query: Vec<String>,
    },
}

#[derive(Subcommand)]
pub(crate) enum SessionCommand {
    /// Export a conversation as Markdown (or HTML with --html).
    Export {
        /// Session id or unique prefix (see `dial sessions`).
        id: String,
        /// File to write (default: session-<id>.md or .html in the current directory).
        path: Option<PathBuf>,
        /// Write HTML instead of Markdown.
        #[arg(long)]
        html: bool,
    },
    /// Give a session a title.
    Rename {
        /// Session id or unique prefix.
        id: String,
        /// New title.
        title: String,
    },
    /// Pack a session and its side history, stream journal, subagent transcripts and referenced
    /// artifacts into one verified, portable zip archive.
    Pack {
        /// Session id or unique prefix.
        id: String,
        /// Archive to write (default: session-<id>.dialpack in the current directory). Never replaces an
        /// existing file.
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// Unpack a session archive into this project. Refuses anything that would overwrite an
    /// existing file, and records the transfer so resume can direct users to the destination.
    Unpack {
        /// Archive written by `dial sessions pack`.
        file: PathBuf,
    },
}

#[cfg(test)]
mod tests;
