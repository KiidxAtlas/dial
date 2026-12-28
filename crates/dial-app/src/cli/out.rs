//! Presentation shared by every `dial <command>`: colour, status marks, fitted tables, paging and
//! hints. Results go to stdout and hints to stderr, so a pipe only ever receives the result.

use crate::ui::text;
use crate::ui::theme::{ColorMode, Glyphs, auto_glyphs, detect_color_mode};
use std::io::{self, BufRead, IsTerminal, Write};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, clap::ValueEnum)]
pub enum ColorChoice {
    /// Colour in a terminal unless NO_COLOR is set.
    #[default]
    Auto,
    Always,
    Never,
}

/// The global presentation flags, fixed once per process by [`configure`].
#[derive(Debug, Clone, Copy, Default)]
pub struct Options {
    pub color: ColorChoice,
    pub quiet: bool,
    pub verbose: bool,
    pub no_pager: bool,
}

static OPTIONS: OnceLock<Options> = OnceLock::new();

/// Records the global flags. Only the first call counts.
pub fn configure(options: Options) {
    let _ = OPTIONS.set(options);
}

fn options() -> Options {
    OPTIONS.get().copied().unwrap_or_default()
}

pub fn verbose() -> bool {
    options().verbose
}

/// What a piece of text means. Colours are the terminal's own palette, so they follow its theme.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Plain,
    Heading,
    Muted,
    Accent,
    Good,
    Warn,
    Bad,
}

impl Role {
    fn code(self) -> Option<&'static str> {
        match self {
            Self::Plain => None,
            Self::Heading => Some("1"),
            Self::Muted => Some("2"),
            Self::Accent => Some("36"),
            Self::Good => Some("32"),
            Self::Warn => Some("33"),
            Self::Bad => Some("31"),
        }
    }
}

/// How to draw on one stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Style {
    pub color: bool,
    pub ascii: bool,
    /// Columns to fit, or `None` for a pipe, where nothing is shortened.
    pub width: Option<usize>,
}

impl Style {
    pub fn stdout() -> Self {
        Self::detect(io::stdout().is_terminal())
    }

    pub fn stderr() -> Self {
        Self::detect(io::stderr().is_terminal())
    }

    fn detect(terminal: bool) -> Self {
        let env = |key: &str| std::env::var(key).ok();
        Self {
            color: use_color(options().color, terminal, &env),
            ascii: auto_glyphs(&env, None) == Glyphs::Ascii,
            width: terminal.then(terminal_width),
        }
    }

    pub fn paint(&self, role: Role, text: &str) -> String {
        match role.code().filter(|_| self.color && !text.is_empty()) {
            Some(code) => format!("\x1b[{code}m{text}\x1b[0m"),
            None => text.to_owned(),
        }
    }
}

fn use_color(choice: ColorChoice, terminal: bool, env: &dyn Fn(&str) -> Option<String>) -> bool {
    match choice {
        ColorChoice::Always => true,
        ColorChoice::Never => false,
        ColorChoice::Auto => terminal && detect_color_mode(env) != ColorMode::None,
    }
}

fn terminal_width() -> usize {
    // Some pseudo-terminals report zero columns.
    match crossterm::terminal::size() {
        Ok((columns, _)) if columns > 0 => usize::from(columns),
        _ => 80,
    }
}

/// Which part of a cell survives when its column is too narrow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fit {
    /// Never shortened: ids, numbers and states.
    Whole,
    /// Keep the start (titles, descriptions), down to this many columns.
    Start(usize),
    /// Keep both ends (model ids), down to this many columns.
    Middle(usize),
    /// Keep the end (paths), down to this many columns.
    End(usize),
}

#[derive(Debug, Clone, Copy)]
pub struct Column {
    title: &'static str,
    role: Role,
    fit: Fit,
    right: bool,
    /// Columns with the highest value are dropped first; `0` is never dropped.
    drop: u8,
}

impl Column {
    pub const fn new(title: &'static str) -> Self {
        Self {
            title,
            role: Role::Plain,
            fit: Fit::Whole,
            right: false,
            drop: 0,
        }
    }
    pub const fn role(mut self, role: Role) -> Self {
        self.role = role;
        self
    }
    pub const fn fit(mut self, fit: Fit) -> Self {
        self.fit = fit;
        self
    }
    pub const fn right(mut self) -> Self {
        self.right = true;
        self
    }
    pub const fn drop_at(mut self, order: u8) -> Self {
        self.drop = order;
        self
    }

    fn floor(&self, natural: usize) -> usize {
        match self.fit {
            Fit::Whole => natural,
            Fit::Start(min) | Fit::Middle(min) | Fit::End(min) => {
                natural.min(min.max(text::width(self.title)))
            }
        }
    }

    fn cell(&self, value: &str, width: usize, ascii: bool) -> String {
        match self.fit {
            Fit::Whole => value.to_owned(),
            Fit::Start(_) => text::ellipsize(value, width, ascii),
            Fit::Middle(_) => ellipsize_middle(value, width, ascii),
            Fit::End(_) => text::ellipsize_start(value, width, ascii),
        }
    }
}

fn ellipsize_middle(value: &str, max: usize, ascii: bool) -> String {
    if text::width(value) <= max {
        return value.to_owned();
    }
    // The tail carries its own mark; the head fills what is left.
    let tail = text::ellipsize_start(value, max.div_ceil(2), ascii);
    let head = text::clip(value, max - text::width(&tail));
    format!("{head}{tail}")
}

const GAP: usize = 2;

/// Renders rows under a header, two spaces apart. On a terminal, low-value columns are dropped and
/// then flexible ones shortened until rows fit; a pipe gets every column in full. Cells must be
/// unstyled single-line text.
pub fn table<const N: usize>(style: &Style, columns: &[Column; N], rows: &[[String; N]]) -> String {
    let natural: [usize; N] = std::array::from_fn(|i| {
        rows.iter()
            .map(|row| text::width(&row[i]))
            .chain(std::iter::once(text::width(columns[i].title)))
            .max()
            .unwrap_or(0)
    });
    let mut shown: Vec<usize> = (0..N).collect();
    let mut widths = natural;
    if let Some(total) = style.width {
        // The last terminal cell stays empty: writing it wraps on some terminals.
        let total = total.saturating_sub(1);
        let gaps = |shown: &[usize]| GAP * shown.len().saturating_sub(1);
        let floor = |i: usize| columns[i].floor(natural[i]);
        while shown.iter().map(|&i| floor(i)).sum::<usize>() + gaps(&shown) > total {
            let Some(at) = (0..shown.len())
                .filter(|&at| columns[shown[at]].drop > 0)
                .max_by_key(|&at| columns[shown[at]].drop)
            else {
                break;
            };
            shown.remove(at);
        }
        let mut spare =
            total.saturating_sub(shown.iter().map(|&i| floor(i)).sum::<usize>() + gaps(&shown));
        for &i in &shown {
            widths[i] = floor(i);
        }
        // One cell at a time, so columns that need room share it evenly.
        while spare > 0 {
            let before = spare;
            for &i in &shown {
                if spare > 0 && widths[i] < natural[i] {
                    widths[i] += 1;
                    spare -= 1;
                }
            }
            if spare == before {
                break;
            }
        }
    }

    let mut out = String::new();
    let mut line = |cells: &dyn Fn(usize) -> (Role, String)| {
        for (at, &i) in shown.iter().enumerate() {
            let (role, cell) = cells(i);
            let pad = " ".repeat(widths[i].saturating_sub(text::width(&cell)));
            let last = at + 1 == shown.len();
            if columns[i].right {
                out.push_str(&pad);
            }
            out.push_str(&style.paint(role, &cell));
            if !last {
                if !columns[i].right {
                    out.push_str(&pad);
                }
                out.push_str(&" ".repeat(GAP));
            }
        }
        out.push('\n');
    };
    line(&|i| (Role::Heading, columns[i].title.to_owned()));
    for row in rows {
        line(&|i| {
            (
                columns[i].role,
                columns[i].cell(&row[i], widths[i], style.ascii),
            )
        });
    }
    out
}

/// A next step or note about the result: dimmed, on stderr, and silent under `--quiet`.
pub fn hint(text: &str) {
    if !options().quiet {
        let style = Style::stderr();
        eprintln!("{}", style.paint(Role::Muted, &fit_hint(text, style.width)));
    }
}

/// Prints sentences and `label: value` lines, wrapped between words to fit a terminal.
pub fn prose(text: &str) {
    println!("{}", wrap(text, Style::stdout().width));
}

/// Wraps lines wider than `width`. A line holding a word that cannot fit, such as a URL, is left to
/// the terminal: a hard break inside the word would be copied with it.
pub fn wrap(text: &str, width: Option<usize>) -> String {
    let Some(room) = width.map(|width| width.saturating_sub(1).max(1)) else {
        return text.to_owned();
    };
    let lines: Vec<String> = text
        .lines()
        .flat_map(|line| {
            let whole =
                text::width(line) <= room || line.split(' ').any(|word| text::width(word) > room);
            if whole {
                vec![line.to_owned()]
            } else {
                text::wrap_words(line, room)
            }
        })
        .collect();
    lines.join("\n")
}

/// `text` after a label that already takes `indent` columns; wrapped lines align under the first.
pub fn beside(indent: usize, text: &str, width: Option<usize>) -> String {
    wrap(text, width.map(|width| width.saturating_sub(indent)))
        .replace('\n', &format!("\n{}", " ".repeat(indent)))
}

/// Puts each ` · ` alternative on its own line when they do not fit side by side, then wraps.
fn fit_hint(text: &str, width: Option<usize>) -> String {
    let narrow = width.is_some_and(|width| text.lines().any(|line| text::width(line) >= width));
    if !narrow {
        return text.to_owned();
    }
    let mut parts = text.split(" · ");
    let mut out = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        let mut chars = part.chars();
        out.push('\n');
        out.extend(chars.next().into_iter().flat_map(char::to_uppercase));
        out.push_str(chars.as_str());
    }
    wrap(&out, width)
}

/// Asks before a destructive change. `yes` answers it; without a terminal to ask on, the error names
/// the flag instead of waiting for input.
pub fn confirm(question: &str, yes: bool) -> anyhow::Result<bool> {
    if yes {
        return Ok(true);
    }
    anyhow::ensure!(
        can_ask(),
        "{question} Pass --yes to confirm; there is no terminal to ask on."
    );
    confirm_on(question, &mut io::stdin().lock(), &mut io::stderr())
}

/// [`confirm`]'s question on the given streams. Anything but `y` or `yes` means no.
pub fn confirm_on(
    question: &str,
    input: &mut impl BufRead,
    output: &mut impl Write,
) -> anyhow::Result<bool> {
    let answer = ask_on(&format!("{question} [y/N] "), input, output)?;
    Ok(matches!(
        answer.trim().to_ascii_lowercase().as_str(),
        "y" | "yes"
    ))
}

/// Whether there is a terminal to ask a question on.
pub fn can_ask() -> bool {
    io::stdin().is_terminal() && io::stderr().is_terminal()
}

/// Prints `prompt` on stderr and reads one line.
pub fn ask(prompt: &str) -> anyhow::Result<String> {
    ask_on(prompt, &mut io::stdin().lock(), &mut io::stderr())
}

fn ask_on(
    prompt: &str,
    input: &mut impl BufRead,
    output: &mut impl Write,
) -> anyhow::Result<String> {
    write!(output, "{prompt}")?;
    output.flush()?;
    let mut answer = String::new();
    input.read_line(&mut answer)?;
    Ok(answer)
}

static JSON_PRINTED: AtomicBool = AtomicBool::new(false);

/// Prints a command's JSON result, once.
pub fn json(value: &impl serde::Serialize) -> anyhow::Result<()> {
    let text = serde_json::to_string_pretty(value)?;
    JSON_PRINTED.store(true, Ordering::Relaxed);
    println!("{text}");
    Ok(())
}

/// The JSON result of a command that failed before it printed one.
pub fn json_error(message: &str) {
    if !JSON_PRINTED.load(Ordering::Relaxed) {
        println!("{}", serde_json::json!({ "error": message }));
    }
}

/// Prints a finished result, through the pager when it is taller than the terminal.
pub fn page(text: &str) {
    let rows = crossterm::terminal::size().map_or(0, |(_, rows)| usize::from(rows));
    let tall = rows > 0 && text.lines().count() >= rows;
    let interactive = io::stdout().is_terminal() && io::stdin().is_terminal();
    if tall && interactive && !options().no_pager {
        let pager = std::env::var("PAGER").ok();
        if let Some(words) = pager_command(pager.as_deref())
            && run_pager(&words, text)
        {
            return;
        }
    }
    print!("{text}");
}

/// The pager's program and arguments. An empty `PAGER` or `cat` turns paging off.
fn pager_command(pager: Option<&str>) -> Option<Vec<String>> {
    let words: Vec<String> = pager
        .unwrap_or("less")
        .split_whitespace()
        .map(str::to_owned)
        .collect();
    (!words.is_empty() && words[0] != "cat").then_some(words)
}

/// Whether the pager ran. Quitting it before the end closes the pipe, which is not a failure.
fn run_pager(words: &[String], text: &str) -> bool {
    let mut command = Command::new(&words[0]);
    command.args(&words[1..]).stdin(Stdio::piped());
    if std::env::var_os("LESS").is_none() {
        // Quit on a short page, keep colours, leave the text on screen.
        command.env("LESS", "FRX");
    }
    let Ok(mut child) = command.spawn() else {
        return false;
    };
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(text.as_bytes());
    }
    child.wait().is_ok()
}

#[cfg(test)]
mod tests;
