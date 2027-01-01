//! Task-scoped schema selection. Routing is local and deterministic; it never executes a tool,
//! reads project files, calls a model, or widens an authorization boundary.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

const TOOL_LIMIT: usize = 6;
const SCHEMA_BYTES: usize = 24 * 1024;
const LEAN_TOOL_LIMIT: usize = 2;
const LEAN_SCHEMA_BYTES: usize = 8 * 1024;
const CONTEXT_LIMIT: usize = 24;
/// Tools routed on earlier turns stay offered so the cached request prefix survives the next turn.
/// The cap bounds how many accumulate; past it the oldest are dropped (one cache break).
const RETAINED_LIMIT: usize = 2 * TOOL_LIMIT;
const LEAN_RETAINED_LIMIT: usize = 2 * LEAN_TOOL_LIMIT;
/// Native web pair offered together for research intent. Small profiles keep it ahead of MCP matches.
const WEB_TOOLS: [&str; 2] = ["web_search", "web_fetch"];

#[derive(Default)]
pub(in crate::agent) struct ToolRouting {
    /// Tools routed for the current user turn.
    pub(in crate::agent) selected: Vec<String>,
    /// Tools routed on earlier turns, oldest first. They remain offered so the system prompt and
    /// tool array do not change back and forth between turns.
    pub(in crate::agent) retained: Vec<String>,
    query: String,
    context: BTreeSet<String>,
    suppressed: BTreeSet<String>,
    followed: BTreeSet<String>,
}
impl ToolRouting {
    pub(in crate::agent) fn unload(&mut self, names: &[String]) {
        self.selected.retain(|name| !names.contains(name));
        self.retained.retain(|name| !names.contains(name));
        self.suppressed.extend(names.iter().cloned());
    }
    /// Whether the user explicitly unloaded `name`; such a tool is not re-offered by gap routing.
    pub(in crate::agent) fn is_suppressed(&self, name: &str) -> bool {
        self.suppressed.contains(name)
    }
}

fn words(text: &str) -> BTreeSet<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(|word| match word.to_lowercase().as_str() {
            "docs" => "documentation".into(),
            "libraries" => "library".into(),
            "dependencies" => "dependency".into(),
            "apis" => "api".into(),
            "pages" => "page".into(),
            "modules" => "module".into(),
            "logs" => "log".into(),
            "migrations" => "migration".into(),
            "projects" => "project".into(),
            "tables" => "table".into(),
            other => other.to_owned(),
        })
        .collect()
}
/// Request prose for intent rules: code spans and identifier-like tokens (`$request_method`,
/// `server.py`, `/usr/bin`) name things the task touches, not capabilities it asks for. A URL
/// still signals URL intent.
fn prose_words(query: &str) -> BTreeSet<String> {
    let text: String = query
        .split('`')
        .step_by(2)
        .flat_map(str::split_whitespace)
        .map(|token| token.trim_end_matches(['.', ',', ';', ':', '?', '!', ')']))
        .filter_map(|token| {
            if token.contains("://") {
                Some("url")
            } else {
                (!token.contains(['_', '$', '/', '\\', '.', '='])).then_some(token)
            }
        })
        .collect::<Vec<_>>()
        .join(" ");
    words(&text)
}
fn any(terms: &BTreeSet<String>, choices: &[&str]) -> bool {
    choices.iter().any(|term| terms.contains(*term))
}
fn parts(name: &str) -> Option<(&str, &str)> {
    name.strip_prefix("mcp__")?.split_once("__")
}
fn entrypoint(name: &str) -> Option<(bool, &str)> {
    let (_, tool) = parts(name)?;
    let terms = words(tool);
    any(&terms, &["list", "search", "resolve", "query"])
        .then(|| (!any(&terms, &["documentation", "library"]), name))
}
fn coding(terms: &BTreeSet<String>) -> bool {
    any(
        terms,
        &[
            "fix",
            "implement",
            "integrate",
            "configure",
            "debug",
            "migrate",
            "upgrade",
            "error",
            "fails",
            "broken",
            "build",
            "refactor",
            "add",
            "develop",
        ],
    )
}

/// Closing delimiter for a quote that opens a whitespace-separated name, e.g. `"logs, q1.csv"`.
fn closing_quote(open: char) -> Option<char> {
    match open {
        '"' => Some('"'),
        '\'' => Some('\''),
        '`' => Some('`'),
        '“' => Some('”'),
        '‘' => Some('’'),
        _ => None,
    }
}

fn ends_quote(chunk: &str, close: char) -> bool {
    chunk
        .trim_end_matches([',', ';', ':', '?', '!', '(', ')', '.'])
        .ends_with(close)
}

/// Source formats in filenames are useful signals; incidental module names (`audio.rs`) are not.
fn source_tools(query: &str) -> Vec<&'static str> {
    const INSPECTION_VERBS: &[&str] = &[
        "inspect",
        "read",
        "analyze",
        "analyse",
        "summarize",
        "summarise",
        "extract",
        "compare",
        "verify",
        "check",
        "audit",
        "investigate",
        "search",
        "find",
        "locate",
        "calculate",
        "compute",
        "count",
        "plot",
        "measure",
        "explain",
        "answer",
        "query",
    ];
    let mut source_file = false;
    let mut supplied_input = false;
    let mut tabular_output = false;
    let mut video_source = false;
    let mut text = Vec::new();
    // Inspection elsewhere in a request must not turn a deliverable's format into an input.
    // Keep this lexical and conservative: explicit tool names are handled separately by select.
    for clause in query.split(['\n', ';']).flat_map(|line| line.split(". ")) {
        let mut output_only = false;
        let clause_start = text.len();
        let mut created_output = false;
        let mut previous = "";
        let mut after_comma = false;
        let mut quote = None;
        let mut chunks = clause.split_whitespace();
        while let Some(chunk) = chunks.next() {
            // Only paired quote delimiters protect a literal name. Apostrophe-led prose such as
            // "'til noon" must not hide the next output clause, nor may "don't" close a filename.
            let mut body = chunk.trim_start_matches('(');
            let mut quoted = quote.is_some();
            let first = body.chars().next();
            if let (None, Some(open), Some(close)) = (quote, first, first.and_then(closing_quote)) {
                let tail = &body[open.len_utf8()..];
                if ends_quote(tail, close) || chunks.clone().any(|part| ends_quote(part, close)) {
                    quote = Some(close);
                    body = tail;
                    quoted = true;
                }
            }
            if quote.is_some_and(|close| ends_quote(body, close)) {
                quote = None;
            }
            let after_previous_comma =
                std::mem::replace(&mut after_comma, chunk.ends_with(',') && quote.is_none());
            let token = chunk.trim_matches([
                '`', '"', '\'', '“', '”', '‘', '’', ',', ';', ':', '?', '!', '(', ')', '.',
            ]);
            if token.is_empty() {
                continue;
            }
            let word = token.to_ascii_lowercase();
            // Creation words can also be nouns ("inspect the export of sales.csv"). Only
            // clause-leading, connector-led or comma-separated verbs introduce an output target,
            // and never a word inside a quoted name.
            let creation_verb = !quoted
                && [
                    "write", "export", "save", "create", "generate", "produce", "output", "make",
                    "render", "record",
                ]
                .contains(&word.as_str())
                && (previous.is_empty()
                    || after_previous_comma
                    || ["and", "then", "please", "to"]
                        .iter()
                        .any(|connector| previous.eq_ignore_ascii_case(connector)));
            previous = token;
            if creation_verb {
                output_only = true;
                created_output = true;
                continue;
            }
            if created_output && ["as", "in", "into", "to"].contains(&word.as_str()) {
                output_only = true;
                continue;
            }
            if ["from", "using", "given", "input", "of", "on", "about"].contains(&word.as_str()) {
                supplied_input |= created_output;
                output_only = false;
            }
            let (extension, filename) = token
                .rsplit_once('.')
                .map_or((token, false), |(_, extension)| (extension, true));
            let format = match extension.to_ascii_lowercase().as_str() {
                "pdf" => Some("pdf"),
                "docx" => Some("docx"),
                "pptx" => Some("pptx"),
                "xlsx" => Some("xlsx"),
                "csv" => Some("csv"),
                "json" | "jsonl" => Some("json"),
                "wav" | "mp3" | "m4a" | "flac" | "ogg" => Some("audio"),
                // Match the video file formats recognized by the local media reader. URLs
                // are not local sources for the video inspector.
                "mp4" | "m4v" | "mov" | "webm" | "mkv" | "avi" if !token.contains("://") => {
                    Some("video")
                }
                "png" | "jpg" | "jpeg" | "webp" | "tiff" => Some("image"),
                "har" => Some("har"),
                "sqlite" | "sqlite3" | "db" => Some("sqlite"),
                "folded" => Some("profile"),
                _ => None,
            };
            // Suppress only an output target phrase, not the rest of a creation clause:
            // "write a script to parse sales.csv" must retain its genuine input.
            if output_only
                && (quoted
                    || format.is_some()
                    || [
                        "a",
                        "an",
                        "the",
                        "as",
                        "in",
                        "into",
                        "to",
                        "new",
                        "file",
                        "format",
                        "named",
                        "called",
                        "summary",
                        "report",
                        "document",
                        "spreadsheet",
                        "workbook",
                        "presentation",
                        "slides",
                        "table",
                        "chart",
                        "image",
                        "audio",
                        "screen",
                        "recording",
                        "recordings",
                        "video",
                        "videos",
                        "screen-recording",
                        "video-recording",
                        "screencast",
                        "screencasts",
                        "clip",
                        "demo",
                        "walkthrough",
                        "data",
                        "dataset",
                    ]
                    .contains(&word.as_str()))
            {
                tabular_output |= matches!(format, Some("csv" | "json"));
                if filename {
                    output_only = false;
                }
                continue;
            }
            output_only = false;
            if filename {
                source_file |= format.is_some();
                video_source |= format == Some("video");
                if let Some(format) = format {
                    text.push(format);
                }
            } else if !token.contains(['/', '\\']) {
                text.push(token);
            }
        }
        // Keep the phrase ordered and inside a clause. Separate mentions of a screen and an
        // audio recording are not a screen recording.
        let mut previous = "";
        for word in text[clause_start..]
            .iter()
            .flat_map(|token| token.split(|c: char| !c.is_alphanumeric()))
            .filter(|word| !word.is_empty())
        {
            let is = |choices: &[&str]| choices.iter().any(|term| word.eq_ignore_ascii_case(term));
            video_source |= is(&["screencast", "screencasts"])
                || (previous.eq_ignore_ascii_case("screen") && is(&["recording", "recordings"]))
                || (previous.eq_ignore_ascii_case("video")
                    && is(&["recording", "recordings", "file", "files", "clip", "clips"]))
                || (is(&["video"])
                    && ["this", "my", "our", "attached", "provided"]
                        .iter()
                        .any(|word| previous.eq_ignore_ascii_case(word)));
            previous = word;
        }
    }
    let terms = words(&text.join(" "));
    let inspect = any(&terms, INSPECTION_VERBS) || (supplied_input && source_file);
    // Questions about supplied captures should not require tool names or inspection jargon.
    // Keep conceptual questions and requests to implement a parser out of this fallback.
    let system_inspect = inspect
        || (!coding(&terms)
            && (any(&terms, &["show", "list"])
                || (source_file && any(&terms, &["what", "which", "where", "why", "how"]))));
    let recording_investigation = video_source
        && (system_inspect
            || supplied_input
            || any(
                &terms,
                &["reconstruct", "review", "watch", "describe", "view"],
            )
            || (!coding(&terms)
                && any(&terms, &["what", "where", "when", "which", "why", "how"])
                && (source_file
                    || any(
                        &terms,
                        &["this", "the", "my", "our", "attached", "provided"],
                    ))));
    let mut names = Vec::new();
    if recording_investigation {
        names.push("video");
        names.push("evidence");
    }
    if system_inspect
        && (any(
            &terms,
            &[
                "trace",
                "traces",
                "otlp",
                "profile",
                "profiles",
                "flamegraph",
            ],
        ) || (source_file && terms.contains("json") && any(&terms, &["span", "spans"])))
    {
        names.push("runtime_inspect");
    }
    if system_inspect && any(&terms, &["har", "openapi"]) {
        names.push("network_inspect");
    }
    if system_inspect
        && (any(&terms, &["sqlite", "database"])
            || (terms.contains("query") && terms.contains("plan")))
    {
        names.push("database");
    }
    // A bare "report" is usually a verb or a deliverable ("each row should report", "write a
    // report"), not a supplied document; a benchmark log-count task paid for `document` and
    // the evidence pair on every request because of it. Formats and "document" still route.
    if inspect
        && any(
            &terms,
            &["document", "documents", "pdf", "docx", "pptx", "slides"],
        )
    {
        names.push("document");
    }
    if (inspect || terms.contains("profile"))
        // A CSV/JSON deliverable is a computation workflow, not inherently an analysis request.
        // Prefer the existing eval path without guessing the file's size or opening it here.
        // Keep genuine analysis, workbook and explicitly large-data intent on the specialist path;
        // explicit tool names are handled by select before these automatic intent rules.
        && (!tabular_output
            || any(
                &terms,
                &[
                    "read", "analyze", "analyse", "inspect", "profile", "correlation", "histogram",
                    "trend", "trends", "plot", "chart", "join", "xlsx", "workbook",
                    "spreadsheet", "large", "million", "gigabyte", "gigabytes",
                ],
            ))
        && any(
            &terms,
            &[
                "data",
                "dataset",
                "datasets",
                "csv",
                "json",
                "xlsx",
                "spreadsheet",
                "workbook",
                "table",
            ],
        )
    {
        names.push("data");
    }
    if any(&terms, &["transcribe", "transcription"])
        || (inspect
            && (any(&terms, &["audio", "speech", "podcast"])
                || (!video_source && any(&terms, &["recording", "recordings"]))))
    {
        names.push("audio");
    }
    if (inspect || any(&terms, &["ocr", "annotate"]))
        && any(
            &terms,
            &[
                "image",
                "images",
                "diagram",
                "diagrams",
                "chart",
                "screenshot",
                "scan",
                "scanned",
                "ocr",
            ],
        )
    {
        names.push("visual");
    }
    // The evidence tool answers citation intent. It used to ride along with every routed format
    // tool, and unattended runs then spent requests on `evidence capture` for plain CSV deliverables.
    // A bare "sources" is usually build or package sources ("uses Debian sources"); it routes
    // evidence only alongside citation intent.
    if !recording_investigation
        && inspect
        && (any(&terms, &["evidence", "citations", "citation", "quotes"])
            || (terms.contains("sources") && any(&terms, &["cite", "cited", "claim", "claims"])))
    {
        names.push("evidence");
    }
    names
}

/// Only a standalone directive at the start of a user request opts into ambient hints.
fn ambient_web(query: &str) -> bool {
    let first = query.lines().next().unwrap_or_default().trim();
    first.eq_ignore_ascii_case("ambient intelligence: on")
        || first.eq_ignore_ascii_case("ambient web: on")
}

fn local_only(query: &str, terms: &BTreeSet<String>) -> bool {
    static NO_WEB: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(?i)\b(?:no|never|without|avoid|do not|don't|don’t)\s+(?:(?:use|using|search|the|external|any|access|go|going)\s+)*(?:internet|network|web|web_search|online|browsing|browse)\b")
            .expect("valid web opt-out pattern")
    });
    terms.contains("offline")
        || (terms.contains("local") && terms.contains("only"))
        || NO_WEB.is_match(query)
}

fn research_experiment(terms: &BTreeSet<String>) -> bool {
    terms.contains("research") && any(terms, &["experiment", "experiments", "benchmark"])
}

fn web_task(query: &str, terms: &BTreeSet<String>) -> Option<&'static str> {
    use crate::agent::behavior::research::WebMode;
    use crate::agent::prompts::recovery;
    if let Some(mode) = WebMode::requested(query) {
        Some(match mode {
            WebMode::Quick => recovery::WEB_QUICK,
            WebMode::Auto => recovery::WEB_AUTO,
            WebMode::Deep => recovery::WEB_COMPARE,
            WebMode::Build => recovery::WEB_BUILD,
            WebMode::Follow => recovery::RESEARCH_HANDOFF,
        })
    } else if ambient_web(query) {
        Some(recovery::AMBIENT_WEB)
    } else if any(terms, &["dependency", "dependencies", "package", "library"])
        && any(
            terms,
            &["advisory", "advisories", "regression", "regressions", "cve"],
        )
    {
        Some(recovery::UPSTREAM_CHECK)
    } else if research_experiment(terms) {
        Some(recovery::RESEARCH_EXPERIMENT)
    } else if terms.contains("research")
        && (terms.contains("follow")
            || (terms.contains("type") && any(terms, &["save", "create", "convert", "turn"])))
    {
        Some(recovery::RESEARCH_HANDOFF)
    } else if terms.contains("exa")
        && any(terms, &["use", "using", "via", "with", "for"])
        && any(terms, &["search", "websearch"])
    {
        Some(recovery::EXA_LOOKUP)
    } else if terms.contains("countersearch")
        || (terms.contains("research")
            && any(terms, &["compare", "alternatives", "evidence", "claims"]))
    {
        Some(recovery::WEB_COMPARE)
    } else if terms.contains("upstream")
        && any(
            terms,
            &[
                "issue",
                "issues",
                "workaround",
                "workarounds",
                "regression",
                "bug",
                "fix",
            ],
        )
    {
        Some(recovery::UPSTREAM_CHECK)
    } else {
        None
    }
}

/// Workflow-specific native tools. A task needs an actual intent, not just an incidental word in
/// a filename. The eligible catalog still decides which of these capabilities exists.
fn native(query: &str, terms: &BTreeSet<String>) -> Vec<&'static str> {
    let mut names = source_tools(query);
    // Web schemas are not a coding core. Offer them directly for web intent rather than
    // making research pay for a discovery round, or every unrelated coding step pay for them.
    // A web server, app or page is something to build, not a request to search the web.
    let web = terms.contains("web")
        && (terms.contains("search")
            || !any(
                terms,
                &[
                    "server",
                    "servers",
                    "app",
                    "application",
                    "site",
                    "page",
                    "frontend",
                ],
            ));
    let web_allowed = !local_only(query, terms);
    if web_allowed
        && (web
            || any(
                terms,
                &["online", "internet", "research", "browse", "websearch"],
            )
            || web_task(query, terms).is_some())
    {
        names.extend(WEB_TOOLS);
        if research_experiment(terms) {
            names.push("autoresearch");
        }
    } else if web_allowed && any(terms, &["http", "https", "url", "website"]) {
        names.push("web_fetch");
    }
    // A page alone is too generic ("a custom 404 page", "verify it responds"): it needs a visual
    // term, while explicit UI surfaces may also be verified or inspected.
    let visual = any(
        terms,
        &["visual", "render", "rendered", "design", "redesign"],
    );
    if any(terms, &["screenshot", "playwright", "browser"])
        || (any(terms, &["ui", "frontend", "layout", "css"])
            && (visual || any(terms, &["verify", "inspect"])))
        || (terms.contains("page") && visual)
    {
        names.push("browser");
    }
    // "Debian packages ... get the source" or "build from source ... no X11 dependencies" names
    // where to fetch or how to build code, not a request to read a dependency's implementation.
    let read_intent = any(terms, &["implementation", "internals"]);
    if (any(terms, &["dependency", "crate", "library", "sdk"])
        && (read_intent
            || (terms.contains("source") && any(terms, &["read", "inspect", "browse", "look"]))))
        || (terms.contains("package") && read_intent)
    {
        names.push("dep_source");
    }
    if (any(terms, &["structural", "ast", "syntax", "pattern"])
        && any(
            terms,
            &[
                "search", "find", "match", "replace", "rewrite", "refactor", "tree", "node",
            ],
        ))
        || (any(terms, &["callers", "usages", "occurrences"])
            && any(terms, &["replace", "rewrite", "refactor"]))
    {
        names.push("ast_search");
        if any(terms, &["replace", "rewrite", "refactor"]) {
            names.push("ast_edit");
        }
    }
    if any(
        terms,
        &[
            "rename",
            "references",
            "definition",
            "definitions",
            "implementations",
            "implementation",
            "callers",
            "usages",
            "hover",
            "signature",
            "diagnostics",
        ],
    ) && any(
        terms,
        &[
            "symbol",
            "symbols",
            "function",
            "method",
            "class",
            "type",
            "struct",
            "trait",
            "interface",
            "enum",
            "module",
        ],
    ) {
        names.push("lsp");
    }
    if any(terms, &["previous", "earlier", "past", "prior", "archived"])
        && any(
            terms,
            &["conversation", "session", "discussed", "turn", "transcript"],
        )
    {
        names.push("session_search");
    }
    // Saved decisions, preferences and conventions are memory; `session_search` returns raw
    // conversation text. "Remember to run the tests" is an instruction, not a recall request, and
    // coding work that merely touches a preference or convention ("add a preferences panel") is
    // not recall either.
    let recall = any(
        terms,
        &[
            "recall",
            "decided",
            "agreed",
            "preference",
            "preferences",
            "preferred",
            "convention",
            "conventions",
        ],
    ) || (terms.contains("decide") && terms.contains("did"))
        || (terms.contains("remember") && any(terms, &["do", "did", "what", "which"]));
    if recall && any(terms, &["we", "our", "my", "you", "us", "i"]) && !coding(terms) {
        names.push("memory");
    }
    if any(
        terms,
        &["history", "regression", "yesterday", "blame", "recent"],
    ) && any(
        terms,
        &[
            "changed",
            "changes",
            "change",
            "introduced",
            "diff",
            "broke",
            "modified",
        ],
    ) {
        names.push("code_history");
    }
    if any(terms, &["breakpoint", "breakpoints"])
        || (terms.contains("debug") && any(terms, &["crash", "stack", "runtime"]))
    {
        names.push("dap");
    }
    // Runtime watching, not code that merely mentions servers, logs or watch modes, nor a service
    // the task asks to keep running.
    let runtime = any(
        terms,
        &[
            "crash",
            "crashes",
            "crashed",
            "errors",
            "exception",
            "exceptions",
            "live",
            "alert",
            "alerts",
            "tail",
        ],
    );
    if any(terms, &["monitor", "monitoring", "traceback"])
        || (any(terms, &["log", "server", "watch"]) && runtime)
    {
        names.push("monitor");
    }
    // Creating pictures, not containers or image-processing code.
    if any(
        terms,
        &["image", "picture", "illustration", "logo", "artwork"],
    ) && any(terms, &["generate", "create", "draw", "make", "design"])
        && !any(terms, &["docker", "container", "dockerfile", "oci"])
    {
        names.push("image_gen");
    }
    // Version-control operations and runtime inventory, not code that merely mentions a branch or
    // a server.
    if any(
        terms,
        &[
            "git", "commit", "commits", "blame", "rebase", "stash", "staged", "unstaged",
        ],
    ) || (terms.contains("pull") && terms.contains("request"))
    {
        names.push("git");
    }
    if terms.contains("mcp") {
        names.push("mcp_servers");
    }
    names
}

fn ranked(
    query: &str,
    candidates: Vec<(String, String)>,
    priority: &impl Fn(&str) -> u8,
) -> Vec<String> {
    crate::agent::model::assistance::discover_with_priority(query, candidates, priority)
        .into_iter()
        .filter(|entry| entry.2)
        .map(|entry| entry.0)
        .collect()
}

/// Candidates the request names explicitly. Tool names that are ordinary English words ("check
/// the result", "find the bug") route only with a backtick, the word "tool", or as the whole
/// request; otherwise a phrase would override deferrals and add schemas no one asked for.
fn explicit(query: &str, candidates: &[(String, String)]) -> Vec<String> {
    let terms = words(query);
    candidates
        .iter()
        .filter(|(name, _)| {
            query.split_whitespace().any(|word| {
                let word_name = word.trim_matches(['`', ',', '.', '"', ';', ':']);
                // A consolidated member's own name selects the successor that exposes it.
                let matches = word_name == name
                    || crate::tools::surface::facade::successor_of(word_name)
                        == Some(name.as_str());
                let name = &word_name.to_owned();
                let common_word = [
                    "document", "data", "audio", "visual", "evidence", "database", "research",
                    "monitor", "task", "message", "goal", "video", "verify", "find", "finish",
                    "memory", "inspect", "history",
                ]
                .contains(&name.as_str());
                matches
                    && (!common_word
                        || query.trim() == name
                        || word.starts_with('`')
                        || terms.contains("tool"))
            })
        })
        .map(|entry| entry.0.clone())
        .collect()
}

fn select(
    query: &str,
    context: &BTreeSet<String>,
    candidates: &[(String, String)],
    video_eligible: bool,
    priority: &impl Fn(&str) -> u8,
) -> Vec<String> {
    let terms = words(query);
    let mut selected = Vec::new();
    // Explicit tool names are strong evidence even if no workflow rule covers that specialist.
    selected.extend(explicit(query, candidates));
    // A consolidated member routes to the successor that now exposes it (`facade::GROUPS`).
    let candidate = |name: &str| candidates.iter().any(|entry| entry.0 == name);
    selected.extend(
        native(query, &prose_words(query))
            .into_iter()
            // A facade may be offered for other readers even when video is disabled.
            .filter(|name| *name != "video" || video_eligible)
            .filter_map(|name| {
                if candidate(name) {
                    return Some(name);
                }
                crate::tools::surface::facade::successor_of(name)
                    .filter(|successor| candidate(successor))
            })
            .map(str::to_owned),
    );
    let mut domain_terms = terms.clone();
    if coding(&terms) {
        for package in context {
            domain_terms.extend(words(package));
        }
    }
    let mut servers: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
    for (name, text) in candidates {
        let Some((server, _)) = parts(name) else {
            continue;
        };
        let server_words = words(server);
        if server.len() >= 3 && !server_words.is_empty() && server_words.is_subset(&domain_terms) {
            servers
                .entry(server.into())
                .or_default()
                .push((name.clone(), text.clone()));
        }
    }
    for (server, tools) in servers {
        let server_words = words(&server);
        let capability = terms
            .difference(&server_words)
            .cloned()
            .collect::<Vec<_>>()
            .join(" ");
        let matches = ranked(&capability, tools.clone(), priority);
        if matches.is_empty() {
            if let Some((_, name)) = tools
                .iter()
                .filter_map(|(name, _)| entrypoint(name))
                .min_by_key(|(generic, name)| (*generic, priority(name), *name))
            {
                selected.push(name.to_owned());
            }
        } else {
            selected.extend(matches);
        }
    }
    // General library-documentation services are useful without the user knowing the server's
    // name. Require a library lookup capability; a vendor-specific docs server is not a substitute.
    let library_task = any(
        &terms,
        &["library", "framework", "sdk", "api", "crate", "package"],
    ) || (coding(&terms) && !context.is_empty());
    if library_task {
        let docs = candidates
            .iter()
            .filter(|(name, text)| {
                let indexed = words(text);
                parts(name).is_some()
                    && indexed.contains("documentation")
                    && any(&indexed, &["library", "libraryid", "libraryname"])
            })
            .cloned()
            .collect();
        // Offer both halves of lookup -> query, rather than requiring an extra discovery round
        // solely because the lookup tool's name scores higher than its consumer.
        selected.extend(
            crate::agent::model::assistance::discover_with_priority(
                "library documentation",
                docs,
                priority,
            )
            .into_iter()
            .take(2)
            .map(|entry| entry.0),
        );
    }
    // Domain-neutral MCP routing requires two non-boilerplate task terms. A single shared word
    // such as 'search', 'file' or 'fix' must not expose an unrelated remote service.
    let mut specific = terms;
    specific.retain(|term| {
        ![
            "a",
            "an",
            "the",
            "and",
            "or",
            "to",
            "for",
            "of",
            "in",
            "on",
            "with",
            "this",
            "that",
            "my",
            "i",
            "it",
            "is",
            "please",
            "need",
            "want",
            "help",
            "use",
            "using",
            "tool",
            "tools",
            "read",
            "get",
            "list",
            "search",
            "find",
            "file",
            "files",
            "fix",
            "code",
            "project",
            "task",
            "documentation",
        ]
        .contains(&term.as_str())
    });
    let relevant = candidates
        .iter()
        .filter(|(name, text)| {
            parts(name).is_some() && specific.intersection(&words(text)).count() >= 2
        })
        .cloned()
        .collect();
    selected.extend(ranked(
        &specific.iter().cloned().collect::<Vec<_>>().join(" "),
        relevant,
        priority,
    ));
    // An explicit inspection request with a distinctive capability in exactly one server's tool
    // names is useful even when the user does not know that server's name. Generic verbs and
    // ambiguous capabilities still require stronger evidence.
    if any(
        &words(query),
        &["inspect", "show", "check", "list", "audit", "view"],
    ) {
        let mut owners: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for (name, _) in candidates {
            if let Some((server, action)) = parts(name) {
                for term in words(action).intersection(&specific) {
                    if term.len() >= 4 || term == "log" {
                        owners
                            .entry(term.clone())
                            .or_default()
                            .insert(server.to_owned());
                    }
                }
            }
        }
        let relevant = candidates
            .iter()
            .filter(|(name, _)| {
                let Some((server, action)) = parts(name) else {
                    return false;
                };
                words(action).iter().any(|term| {
                    owners
                        .get(term)
                        .is_some_and(|servers| servers.len() == 1 && servers.contains(server))
                })
            })
            .cloned()
            .collect();
        selected.extend(ranked(query, relevant, priority));
    }
    let mut seen = BTreeSet::new();
    selected.retain(|name| seen.insert(name.clone()));
    selected
}

/// A successful discovery makes same-server consumers of the discovered resource relevant.
/// Match schemas, never instructions or tool names supplied in untrusted result prose.
fn followups(
    source: &str,
    candidates: &[(String, String)],
    priority: &impl Fn(&str) -> u8,
) -> Vec<String> {
    let Some((server, action)) = parts(source) else {
        return Vec::new();
    };
    if entrypoint(source).is_none() {
        return Vec::new();
    }
    let mut resources = words(action);
    resources.retain(|word| {
        ![
            "list", "search", "resolve", "query", "get", "read", "id", "by",
        ]
        .contains(&word.as_str())
    });
    if resources.is_empty() {
        return Vec::new();
    }
    let candidates = candidates
        .iter()
        .filter(|(name, text)| {
            let Some((other_server, tool)) = parts(name) else {
                return false;
            };
            server == other_server
                && any(&words(tool), &["get", "read", "query"])
                && !resources.is_disjoint(&words(text))
        })
        .cloned()
        .collect();
    ranked(
        &resources.into_iter().collect::<Vec<_>>().join(" "),
        candidates,
        priority,
    )
}

impl Agent<'_> {
    pub(in crate::agent) fn web_research_available(&self, offered: &[String]) -> bool {
        use crate::agent::behavior::failure_guidance::Capability;
        !self.tool_routing.is_suppressed("web_search")
            && !local_only(
                &self.tool_routing.query,
                &prose_words(&self.tool_routing.query),
            )
            && matches!(
                self.recovery_capability("web_search", offered),
                Some(Capability::Offered | Capability::Loadable)
            )
    }

    pub(in crate::agent) fn web_task_guidance(&self) -> Option<&'static str> {
        let query = &self.tool_routing.query;
        let hint = web_task(query, &prose_words(query))?;
        self.web_research_available(&self.offered()).then_some(hint)
    }

    /// Recall is untrusted: never route tools or construct a query from a saved fact.
    pub(in crate::agent) fn revalidate_web_memory(&self, saved: &str) -> bool {
        let query = &self.tool_routing.query;
        let terms = prose_words(query);
        if !any(
            &terms,
            &[
                "research",
                "latest",
                "current",
                "recent",
                "today",
                "revalidate",
            ],
        ) && web_task(query, &terms).is_none()
        {
            return false;
        }
        // PreparedRecall renders one JSON record per line. The storage timestamp dates
        // the memory operation, not the external claim.
        static DATE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
            regex::Regex::new(r"\b[0-9]{4}-(?:0[1-9]|1[0-2])-(?:0[1-9]|[12][0-9]|3[01])\b")
                .expect("valid memory date pattern")
        });
        saved
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .any(|item| {
                let content = item["content"].as_str().unwrap_or_default();
                let source = item["source"].as_str().unwrap_or_default();
                DATE.is_match(content)
                    && [content, source]
                        .iter()
                        .any(|text| text.contains("https://") || text.contains("http://"))
            })
            && self.web_research_available(&self.offered())
    }

    pub(in crate::agent) fn begin_tool_routing(&mut self, query: &str) {
        let previous = std::mem::take(&mut self.tool_routing);
        self.tool_routing = ToolRouting {
            // Preserve the directive boundary; a single-line preview erases explicit opt-in.
            query: dial_core::text::truncate_chars(query.trim(), 4096),
            retained: self.carried_task_tools(previous),
            ..Default::default()
        };
        self.refresh_task_tools();
    }

    /// Earlier routed tools that are still automatic candidates, oldest first and capped.
    /// Dropping them at each turn boundary rewrote the system prompt and tool array, so a provider
    /// prompt cache was invalidated (history included) whenever one turn routed a tool.
    fn carried_task_tools(&self, previous: ToolRouting) -> Vec<String> {
        if !self.automatic_tool_routing() {
            return Vec::new();
        }
        let small = self.lean_local() || self.minimal_tools();
        let eligible: BTreeSet<String> = self
            .eligible_candidates()
            .into_iter()
            .map(|(name, _, _)| name)
            .filter(|name| {
                self.tool_readiness(name).automatic_candidate()
                    && (!small || parts(name).is_some() || WEB_TOOLS.contains(&name.as_str()))
            })
            .collect();
        let mut seen = BTreeSet::new();
        let mut carried: Vec<String> = previous
            .retained
            .into_iter()
            .chain(previous.selected)
            .filter(|name| eligible.contains(name) && seen.insert(name.clone()))
            .collect();
        let limit = if small {
            LEAN_RETAINED_LIMIT
        } else {
            RETAINED_LIMIT
        };
        let excess = carried.len().saturating_sub(limit);
        carried.drain(..excess);
        carried
    }

    pub(in crate::agent) fn observe_tool_routing(&mut self, call: &ToolCall, output: &ToolOutput) {
        if self.tool_routing.query.is_empty()
            || !self.automatic_tool_routing()
            || output.is_error
            || crate::runtime::execution::ToolStatus::from_output(output)
                != crate::runtime::execution::ToolStatus::Ok
        {
            return;
        }
        let signals = super::task_context::signals(call, output);
        let before = self.tool_routing.context.len();
        for signal in signals {
            if self.tool_routing.context.len() >= CONTEXT_LIMIT {
                break;
            }
            self.tool_routing.context.insert(signal);
        }
        let mut changed = self.tool_routing.context.len() != before && self.refresh_task_tools();
        if parts(&call.name).is_some()
            && entrypoint(&call.name).is_some()
            && self.tool_routing.followed.len() < CONTEXT_LIMIT
            && self.tool_routing.followed.insert(call.name.clone())
        {
            let matches = followups(&call.name, &self.automatic_candidates(), &|name| {
                self.tool_readiness(name).routing_priority()
            });
            changed |= self.add_task_tools(matches, true);
        }
        if changed {
            self.rebuild_system();
        }
    }

    fn automatic_tool_routing(&self) -> bool {
        !self.hermetic
            && !self.stable_tool_offer()
            && !self.lean_tools
            && self.config.harness.tools == config::tools::default_tools()
    }

    fn refresh_task_tools(&mut self) -> bool {
        if !self.automatic_tool_routing() {
            return false;
        }
        let candidates = self.automatic_candidates();
        let mut matches = select(
            &self.tool_routing.query,
            &self.tool_routing.context,
            &candidates,
            self.ext.contains("video") && self.tool_eligible("video"),
            &|name| self.tool_readiness(name).routing_priority(),
        );
        // Small contexts keep the core offer and route requested MCP capabilities plus the native
        // web pair. The pair leads, so an incidental MCP match cannot take the bounded slots first.
        if self.lean_local() || self.minimal_tools() {
            matches.retain(|name| parts(name).is_some() || WEB_TOOLS.contains(&name.as_str()));
        }
        self.add_task_tools(matches, false)
    }

    /// Tool and schema caps for the routed selection on this profile.
    fn routing_limits(&self) -> (usize, usize) {
        if self.lean_local() || self.minimal_tools() {
            (LEAN_TOOL_LIMIT, LEAN_SCHEMA_BYTES)
        } else {
            (TOOL_LIMIT, SCHEMA_BYTES)
        }
    }

    fn add_task_tools(&mut self, mut matches: Vec<String>, followup: bool) -> bool {
        let small = self.lean_local() || self.minimal_tools();
        if small {
            matches.sort_by_key(|name| !WEB_TOOLS.contains(&name.as_str()));
        }
        let before = self.tool_routing.selected.len();
        let (tool_limit, schema_limit) = self.routing_limits();
        // One follow-up can use an additional slot, but not additional schema bytes.
        let tool_limit = tool_limit + usize::from(followup);
        let mut bytes = self
            .schemas(&self.tool_routing.selected)
            .map(|schemas| {
                schemas
                    .iter()
                    .map(|schema| schema.to_string().len())
                    .sum::<usize>()
            })
            .unwrap_or(schema_limit);
        // Monotonic within a turn: new evidence may add tools, but never churn existing schemas.
        // Explicit unloads are suppressed until the next external request.
        for name in matches {
            if self.tool_routing.selected.len() >= tool_limit {
                break;
            }
            let Some(schema) = self
                .schemas(std::slice::from_ref(&name))
                .ok()
                .and_then(|mut s| s.pop())
            else {
                continue;
            };
            let size = schema.to_string().len();
            if size <= schema_limit.saturating_sub(bytes) {
                bytes += size;
                self.tool_routing.selected.push(name);
            }
        }
        self.tool_routing.selected.len() != before
    }
}

#[cfg(test)]
mod tests;
