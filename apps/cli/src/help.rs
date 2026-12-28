//! What `dial -h`, `dial <command> --help` and `dial help <topic>` say beyond the generated
//! argument reference. Tests parse every example and check that every command has an entry.

use dial::cli::out::{self, Role, Style};

const DOCS: &str = "https://github.com/KiidxAtlas/dial/blob/main/docs";

pub(crate) struct CommandHelp {
    pub(crate) name: &'static str,
    pub(crate) examples: &'static [(&'static str, &'static str)],
    pub(crate) related: &'static [&'static str],
    /// File under `docs/`, without its extension.
    pub(crate) docs: &'static str,
}

const fn entry(
    name: &'static str,
    examples: &'static [(&'static str, &'static str)],
    related: &'static [&'static str],
    docs: &'static str,
) -> CommandHelp {
    CommandHelp {
        name,
        examples,
        related,
        docs,
    }
}

pub(crate) const COMMANDS: &[CommandHelp] = &[
    entry(
        "sessions",
        &[
            ("dial sessions", "List this project's sessions"),
            (
                "dial sessions search \"login bug\"",
                "Find one by what was said",
            ),
            ("dial sessions show latest", "Summarize the latest one"),
        ],
        &["share", "attach", "watch"],
        "terminal-sessions",
    ),
    entry(
        "review",
        &[
            ("dial review", "Review uncommitted changes"),
            ("dial review --base main", "Review this branch against main"),
        ],
        &["commit"],
        "terminal-commands",
    ),
    entry(
        "commit",
        &[
            ("dial commit --dry-run", "Preview the message"),
            ("dial commit --push", "Commit and push"),
            ("dial commit -c \"fixes #42\"", "Guide the message"),
        ],
        &["review"],
        "terminal-commands",
    ),
    entry(
        "models",
        &[
            ("dial models", "List chat models you can use now"),
            ("dial models find qwen", "Search by name"),
            (
                "dial models recommend",
                "See which local models fit in memory",
            ),
        ],
        &["setup", "auth", "config"],
        "terminal-models",
    ),
    entry(
        "config",
        &[
            ("dial config list --changed", "Show what you have changed"),
            ("dial config set approval write", "Change a setting"),
            ("dial config edit", "Open the settings file in $EDITOR"),
        ],
        &["models", "doctor"],
        "configuration",
    ),
    entry(
        "setup",
        &[(
            "dial setup -m mlx-community/Qwen3-4B-4bit",
            "Download, check and save a local model",
        )],
        &["models", "doctor"],
        "setup",
    ),
    entry(
        "doctor",
        &[
            ("dial doctor", "Show problems and how to fix them"),
            ("dial doctor --all", "List every optional capability"),
            ("dial doctor --fix bun", "Preview one setup"),
        ],
        &["setup", "config"],
        "setup",
    ),
    entry(
        "login",
        &[
            ("dial login", "List providers you can sign in to"),
            ("dial login openai", "Sign in to one"),
        ],
        &["auth", "models"],
        "provider-catalog",
    ),
    entry(
        "auth",
        &[
            ("dial auth", "List signed-in accounts"),
            ("dial auth login openai", "Sign in"),
            ("dial auth key set", "Save an API key"),
        ],
        &["login", "models"],
        "provider-catalog",
    ),
    entry(
        "share",
        &[
            ("dial share", "Upload the latest session, encrypted"),
            ("dial share --gist", "Use a secret GitHub gist instead"),
        ],
        &["sessions"],
        "share-stats-telemetry",
    ),
    entry(
        "search",
        &[
            ("dial search \"rust 2024 edition\"", "Search the web"),
            (
                "dial search -l 3 --recency week \"tokio release\"",
                "Recent results only",
            ),
        ],
        &["config"],
        "execution-and-web",
    ),
    entry(
        "lsp",
        &[
            ("dial lsp", "Show language server status"),
            (
                "dial lsp definition src/main.rs --line 10 --column 5",
                "Find a definition",
            ),
        ],
        &["doctor"],
        "rpc-and-acp",
    ),
    entry(
        "attach",
        &[("dial attach latest", "Join the latest running session")],
        &["watch", "sessions"],
        "terminal-sessions",
    ),
    entry(
        "watch",
        &[
            ("dial watch", "Follow the latest session"),
            ("dial watch 5e35fc37", "Follow a particular one"),
        ],
        &["attach", "sessions"],
        "application-monitoring",
    ),
    entry(
        "run",
        &[(
            "dial run --name web -- npm run dev",
            "Run a server that Dial can watch",
        )],
        &["ps", "watch"],
        "application-monitoring",
    ),
    entry(
        "schedule",
        &[
            ("dial schedule", "List schedules"),
            (
                "dial schedule add \"summarize new issues\" --every 1d",
                "Run a prompt daily",
            ),
            ("dial schedule run", "Run schedules as they come due"),
        ],
        &["run"],
        "background-services",
    ),
    entry(
        "skills",
        &[
            ("dial skills", "List installed skills"),
            ("dial skills sources", "Find skills you can import"),
            ("dial skills disable debugging", "Turn one off here"),
        ],
        &["config"],
        "skills",
    ),
    entry(
        "update",
        &[
            ("dial update --check", "See whether a release is available"),
            ("dial update", "Install the latest release"),
        ],
        &["doctor"],
        "release-and-install",
    ),
    entry(
        "completions",
        &[
            ("dial completions install", "Set up your current shell"),
            ("dial completions zsh", "Print a completion script"),
        ],
        &["config"],
        "terminal-shell",
    ),
    entry(
        "stats",
        &[
            ("dial stats --since 7d", "Summarize the last week"),
            ("dial stats --by project", "Break usage down by project"),
            ("dial stats --serve", "Open a local dashboard"),
        ],
        &["sessions", "ps"],
        "share-stats-telemetry",
    ),
    entry(
        "ps",
        &[
            ("dial ps --watch", "Keep the list up to date"),
            ("dial ps logs 4242 --follow", "Follow a process's output"),
            ("dial ps stop 4242", "End a process"),
        ],
        &["run", "stats"],
        "background-services",
    ),
    entry(
        "images",
        &[
            ("dial images", "Show image settings and storage"),
            ("dial images doctor", "Find setup problems"),
        ],
        &["models", "doctor"],
        "image-generation",
    ),
    entry(
        "private",
        &[("dial private", "Type a question; nothing is saved")],
        &["sessions"],
        "terminal-sessions",
    ),
    entry(
        "rpc",
        &[("dial rpc", "Start a session another program controls")],
        &["acp", "serve"],
        "rpc-and-acp",
    ),
    entry(
        "acp",
        &[("dial acp", "Start the server an editor connects to")],
        &["rpc"],
        "rpc-and-acp",
    ),
    entry(
        "serve",
        &[
            ("dial serve --status", "Check the background service"),
            ("dial serve --stop", "Stop it"),
        ],
        &["relay", "browser-relay", "rpc"],
        "background-services",
    ),
    entry(
        "relay",
        &[(
            "dial relay --bind 127.0.0.1:7331",
            "Host live session sharing on this machine",
        )],
        &["serve", "browser-relay", "share"],
        "collab",
    ),
    entry(
        "browser-relay",
        &[
            ("dial browser-relay status", "Check the Chrome connection"),
            ("dial browser-relay install", "Set up the extension"),
        ],
        &["serve", "relay"],
        "tools",
    ),
    entry(
        "provider-batch",
        &[("dial provider-batch --help", "See the paid batch actions")],
        &["models"],
        "provider-batches",
    ),
    entry(
        "understanding",
        &[
            (
                "dial understanding",
                "Summarize what Dial knows about this project",
            ),
            ("dial understanding --full", "Print everything"),
        ],
        &["experience"],
        "memory-and-learning",
    ),
    entry(
        "experience",
        &[("dial experience", "Show lessons and recipes from past work")],
        &["understanding"],
        "memory-and-learning",
    ),
    entry(
        "annotate",
        &[(
            "dial annotate --help",
            "See how to record feedback on a file",
        )],
        &["review"],
        "terminal-commands",
    ),
    entry(
        "learn",
        &[("dial learn --help", "See the plugin's commands")],
        &["dev"],
        "improvement",
    ),
    entry(
        "dev",
        &[
            ("dial dev gc", "Preview cleaning up old data"),
            ("dial dev rules", "List this project's stream rules"),
        ],
        &["doctor", "stats"],
        "improvement",
    ),
];

/// The text after a command's own options.
pub(crate) fn after_help(name: &str, header: impl Fn(&str) -> String) -> Option<String> {
    let help = COMMANDS.iter().find(|help| help.name == name)?;
    let width = help.examples.iter().map(|(line, _)| line.len()).max()?;
    let mut out = format!("{}\n", header("Examples:"));
    for (line, what) in help.examples {
        out.push_str(&format!("  {line:<width$}  {what}\n"));
    }
    let related: Vec<String> = help
        .related
        .iter()
        .map(|name| format!("dial {name}"))
        .collect();
    out.push_str(&format!(
        // The line break is inside the heading: clap counts text after a styled heading as part
        // of the line before it, and would wrap the link too early.
        "\n{} {}{} {DOCS}/{}.md\n\nSee `dial --help` for global options; session options only apply where supported.",
        header("Related:"),
        related.join(" · "),
        header("\nDocs:"),
        help.docs,
    ));
    Some(out)
}

/// One screen for `dial -h`; `dial --help` has every command and option.
pub(crate) fn short(style: &Style) -> String {
    const SECTIONS: &[(&str, &[(&str, &str)])] = &[
        (
            "Start",
            &[
                ("dial", "Open Dial in this project"),
                ("dial \"fix the failing test\"", "Open it with a request"),
                ("dial -c", "Continue the latest session"),
                ("dial -r [id]", "Resume another session"),
                (
                    "dial -p \"summarize README.md\"",
                    "Print one answer and exit",
                ),
            ],
        ),
        (
            "Commands",
            &[
                ("sessions", "Find, resume, export or delete sessions"),
                ("review, commit", "Check your changes, then commit them"),
                ("models, login", "Choose a model or sign in to a provider"),
                ("config, doctor", "Change settings or fix a setup problem"),
                ("stats, ps", "See usage and running processes"),
            ],
        ),
        (
            "Common options",
            &[
                ("-m, --model <name>", "Use this model"),
                ("--approval <mode>", "ask, write, auto or readonly"),
                ("-y, --yes", "Approve every action without asking"),
                ("-C, --dir <path>", "Work in another directory"),
            ],
        ),
    ];
    let width = SECTIONS
        .iter()
        .flat_map(|(_, rows)| *rows)
        .map(|(left, _)| left.len())
        .max()
        .unwrap_or(0);
    let mut out = String::from("Dial, a coding agent for your terminal\n");
    for (title, rows) in SECTIONS {
        out.push_str(&format!("\n{}\n", style.paint(Role::Heading, title)));
        for (left, right) in *rows {
            let left = style.paint(Role::Accent, &format!("{left:<width$}"));
            let right = out::beside(width + 4, right, style.width);
            out.push_str(&format!("  {left}  {right}\n"));
        }
    }
    let topics: Vec<&str> = TOPICS.iter().map(|(name, ..)| *name).collect();
    let more = format!(
        "\nEverything: `dial --help` · one command: `dial <command> --help`\n`dial help <topic>`: {}",
        topics.join(", ")
    );
    out.push_str(&out::wrap(&more, style.width));
    out.push('\n');
    out
}

/// `(name, docs page, text)`.
pub(crate) const TOPICS: &[(&str, &str, &str)] = &[
    (
        "approvals",
        "configuration",
        "Approvals decide when Dial stops to ask.

  ask       Before every edit and command
  write     Only before destructive actions or ones outside the project
  auto      Never; `-y` and `--yes` do the same
  readonly  Never edits files or runs commands that change anything

  dial --approval write              This session
  dial config set approval write     Every session
  dial -p --allow edit,bash \"…\"      Approve named tools for one run

Shift+Tab changes the mode while you work. `--approval yolo` goes further than auto: it also
runs tool calls recovered from the model's text.",
    ),
    (
        "sandbox",
        "shell",
        "The sandbox limits what shell commands can reach. It is separate from approvals.

  off     Commands run normally (default)
  dev     Commands write only inside the project; secrets are hidden
  strict  Project only, with no network

  dial --sandbox dev                 This session
  dial config set sandbox.mode dev   Every session",
    ),
    (
        "scripting",
        "scripting",
        "Results go to stdout. Hints, progress and errors go to stderr.

  dial -p \"…\" --output-format json    One JSON result
  dial -p \"…\" --output-schema s.json  An answer that must match a JSON Schema
  dial sessions --json | jq            JSON from any command that lists or shows something
  git diff | dial -p \"explain this\"   Input from a pipe

Dial never prompts when input is not a terminal; the error names the flag to add, such as
`--yes`. Piped tables keep every column at full width.",
    ),
    (
        "exit-codes",
        "scripting",
        "  0    Done
  1    Something failed: a provider, a setting or the command itself
  2    Wrong usage; with -p, also an incomplete, blocked or interrupted answer
  3    With -p, a tool needed approval and did not have it

With `-p --output-format json` the result also carries the error text.",
    ),
    (
        "output",
        "scripting",
        "  --color auto|always|never  Colour (auto also respects NO_COLOR)
  --quiet                    Results only, without hints
  --verbose                  Extra details, such as full paths
  --no-pager                 Print long output directly

Long output opens in $PAGER, or `less` when it is not set.",
    ),
];

pub(crate) fn topic(name: &str) -> Option<String> {
    let (_, docs, text) = TOPICS.iter().find(|(topic, ..)| *topic == name)?;
    Some(format!("{text}\n\nDocs: {DOCS}/{docs}.md\n"))
}

#[cfg(test)]
mod tests;
