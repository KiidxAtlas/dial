//! Ready-to-send `read`/`search` calls for a shell command that only looks things up.
//!
//! The translation is all or nothing: one stage without a faithful equivalent (another program,
//! an unsupported flag, an expansion) yields `None` and the caller keeps its generic hint. A wrong
//! call would cost the model more than no call. Stages that only shorten the display (`head`,
//! `cut -c`) are folded into the call or dropped, since the tools bound their own output.
//!
//! [`printed`] uses the same parser to say what a command made only of reads prints, so that its
//! result can be shown as native reads instead.
use super::{
    FlatSegment, extract_flat_shell_command_segments, is_cd, is_printing_line, trim_count,
};
use serde_json::{Map, Value, json};

/// `read` accepts at most this many `paths` per call.
const MAX_READ_PATHS: usize = 16;
/// Surrounding lines `search` action=text can return.
const MAX_CONTEXT: usize = 10;
/// Matches and paths `search` returns per page.
const MAX_LIMIT: usize = 500;
/// The hint repeats with every later request, so a long one is worse than the generic line.
const MAX_HINT_BYTES: usize = 1_200;

/// Maps a path operand, as typed after an optional leading `cd DIR`, to the path the file tools
/// take. `None` when they would refuse it or it does not exist.
pub(in crate::tools::exec) type Locate<'a> = &'a dyn Fn(Option<&str>, &str) -> Option<String>;

/// One lookup, before reads are merged into a single call.
enum Lookup {
    Read(Vec<Source>),
    /// Backend owner (`grep` or `glob`) and the public `search` arguments.
    Search(&'static str, Map<String, Value>),
}

/// Lines of one file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Span {
    /// First line (from 1) and last line, `None` for the end of the file.
    Lines(usize, Option<usize>),
    /// This many lines at the end of the file.
    Last(usize),
}

/// One stretch of a file that a command prints.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Source {
    pub(crate) path: String,
    pub(crate) span: Span,
    /// Prefixed with line numbers, as by `cat -n`.
    pub(crate) numbered: bool,
    /// Characters kept of each line by `cut -c`.
    pub(crate) columns: Option<usize>,
}

impl Source {
    /// The `read` path with its line selector.
    fn selector(&self) -> String {
        let path = &self.path;
        match self.span {
            Span::Lines(1, None) => path.clone(),
            Span::Lines(start, None) => format!("{path}:{start}-"),
            Span::Lines(start, Some(end)) => format!("{path}:{start}-{end}"),
            Span::Last(lines) => format!("{path}:-{lines}"),
        }
    }
}

/// One piece of a command's output, in order.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Printed {
    /// Literal `echo` output, including its newline.
    Text(String),
    Source(Source),
}

/// What a command made only of file reads and `echo` separators should print, or `None` for any
/// other command. Paths are relative to the command's directory. This is a prediction: quoting is
/// not modelled in full, so a caller must compare it with the real output before relying on it.
pub(crate) fn printed(command: &str) -> Option<Vec<Printed>> {
    let mut segments = extract_flat_shell_command_segments(command);
    let directory = leading_directory(&mut segments)?;
    let locate = |path: &str| {
        (!path.is_empty() && !path.starts_with('-')).then(|| match &directory {
            Some(directory) => std::path::Path::new(directory)
                .join(path)
                .to_str()
                .map(str::to_owned),
            None => Some(path.to_owned()),
        })?
    };
    let mut parts = Vec::new();
    let mut rest = segments.as_slice();
    while let Some((head, tail)) = rest.split_first() {
        let stages = tail.iter().take_while(|stage| stage.piped_stdin).count();
        if stages == 0 && is_printing_line(&head.text) {
            let words = words(&head.text)?;
            let [program, text @ ..] = words.as_slice() else {
                return None;
            };
            // `printf` formats and `echo` options are not modelled; `echo ---` has no option.
            let option =
                |word: &String| word.starts_with('-') && !word.trim_matches('-').is_empty();
            if program != "echo" || text.first().is_some_and(option) {
                return None;
            }
            parts.push(Printed::Text(format!("{}\n", text.join(" "))));
        } else {
            let Lookup::Read(sources) = lookup(head, &tail[..stages], &locate)? else {
                return None;
            };
            parts.extend(sources.into_iter().map(Printed::Source));
        }
        rest = &tail[stages..];
    }
    parts
        .iter()
        .any(|part| matches!(part, Printed::Source(_)))
        .then_some(parts)
}

/// Removes a leading `cd DIR` and returns its directory; the outer `None` is an unsupported `cd`.
fn leading_directory(segments: &mut Vec<FlatSegment>) -> Option<Option<String>> {
    if segments.len() < 2 || segments[1].piped_stdin || !is_cd(&segments[0].text) {
        return Some(None);
    }
    let words = words(&segments.remove(0).text)?;
    let [_, target] = words.as_slice() else {
        return None;
    };
    Some(Some(literal_path(target)?.to_owned()))
}

/// The one-line hint for `command`, or `None` unless every stage translates and every tool it
/// needs is in `offered` (backend names).
pub(in crate::tools::exec) fn hint(
    offered: &[&str],
    command: &str,
    locate: Locate<'_>,
) -> Option<String> {
    let mut segments = extract_flat_shell_command_segments(command);
    let directory = leading_directory(&mut segments)?;
    segments.retain(|segment| segment.piped_stdin || !is_printing_line(&segment.text));
    let locate = |path: &str| locate(directory.as_deref(), literal_path(path)?);

    let mut reads = Vec::new();
    let mut searches = Vec::new();
    let mut rest = segments.as_slice();
    while let Some((head, tail)) = rest.split_first() {
        let stages = tail.iter().take_while(|stage| stage.piped_stdin).count();
        match lookup(head, &tail[..stages], &locate)? {
            // `:` starts a selector in a `read` path.
            Lookup::Read(sources)
                if offered.contains(&"read")
                    && !sources.iter().any(|source| source.path.contains(':')) =>
            {
                reads.extend(sources.iter().map(Source::selector));
            }
            Lookup::Search(owner, args) if offered.contains(&owner) => {
                searches.push(Value::Object(args));
            }
            _ => return None,
        }
        rest = &tail[stages..];
    }
    let calls: Vec<String> = reads
        .chunks(MAX_READ_PATHS)
        .map(|paths| format!("`read` {}", json!({"action": "file", "paths": paths})))
        .chain(searches.iter().map(|args| format!("`search` {args}")))
        .collect();
    let advice = match calls.len() {
        0 => return None,
        1 => "This lookup needs no shell. Next time call",
        _ => "These lookups need no shell. Next time send these calls together in one response:",
    };
    let line = format!("[hint] {advice} {}", calls.join(" and "));
    (line.len() <= MAX_HINT_BYTES).then_some(line)
}

fn lookup(
    head: &FlatSegment,
    stages: &[FlatSegment],
    locate: &dyn Fn(&str) -> Option<String>,
) -> Option<Lookup> {
    let words = words(&head.text)?;
    let (program, args) = words.split_first()?;
    let mut lookup = match program.as_str() {
        "cat" | "head" | "tail" | "sed" => Lookup::Read(read_sources(program, args, locate)?),
        "grep" | "rg" => Lookup::Search(
            "grep",
            text_search(program, args, !head.text.contains(['\'', '"']), locate)?,
        ),
        "find" => Lookup::Search("glob", path_search(args, locate)?),
        _ => return None,
    };
    for stage in stages {
        let words = self::words(&stage.text)?;
        let stage_words: Vec<&str> = words.iter().map(String::as_str).collect();
        match stage_words.as_slice() {
            ["cut", "-c", columns] => keep_columns(&mut lookup, columns)?,
            ["cut", columns] => keep_columns(&mut lookup, columns.strip_prefix("-c")?)?,
            ["head", options @ ..] if only_line_count(options) => {
                keep_first(&mut lookup, trim_count(&stage.text))?;
            }
            _ => return None,
        }
    }
    Some(lookup)
}

/// Applies `| cut -c1-N`, which only narrows the display.
fn keep_columns(lookup: &mut Lookup, columns: &str) -> Option<()> {
    let (first, last) = columns.split_once('-')?;
    let last: usize = last.parse().ok()?;
    if !matches!(first, "" | "1") || last == 0 {
        return None;
    }
    if let Lookup::Read(sources) = lookup {
        for source in sources {
            source.columns = Some(source.columns.map_or(last, |columns| columns.min(last)));
        }
    }
    Some(())
}

/// Applies `| head -N` to a lookup.
fn keep_first(lookup: &mut Lookup, lines: usize) -> Option<()> {
    if lines == 0 {
        return None;
    }
    match lookup {
        Lookup::Read(sources) => {
            // The first N lines of several stretches are not one range.
            let [source] = sources.as_mut_slice() else {
                return None;
            };
            let Span::Lines(start, end) = source.span else {
                return None;
            };
            let last = start.saturating_add(lines - 1);
            source.span = Span::Lines(start, Some(end.map_or(last, |end| end.min(last))));
        }
        Lookup::Search(_, args) => {
            args.insert("limit".into(), json!(lines.min(MAX_LIMIT)));
        }
    }
    Some(())
}

/// `-N`, `-n N`, `-nN` or `--lines=N` and nothing else (an empty list is the default count).
fn only_line_count(options: &[&str]) -> bool {
    let number = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    match options {
        [] => true,
        ["-n" | "--lines", count] => number(count),
        [option] => option
            .strip_prefix("--lines=")
            .or_else(|| option.strip_prefix("-n"))
            .or_else(|| option.strip_prefix('-'))
            .is_some_and(number),
        _ => false,
    }
}

fn read_sources(
    program: &str,
    args: &[String],
    locate: &dyn Fn(&str) -> Option<String>,
) -> Option<Vec<Source>> {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let source = |path: &str, span, numbered| {
        Some(Source {
            path: locate(path)?,
            span,
            numbered,
            columns: None,
        })
    };
    let whole = Span::Lines(1, None);
    match (program, args.as_slice()) {
        // Implementations disagree on whether numbering restarts for a second file.
        ("cat", ["-n", path]) => Some(vec![source(path, whole, true)?]),
        ("cat", files) if !files.is_empty() => files
            .iter()
            .map(|path| source(path, whole, false))
            .collect(),
        ("head" | "tail", [options @ .., path]) if only_line_count(options) => {
            let lines = trim_count(&format!("{program} {}", options.join(" ")));
            let span = match program {
                _ if lines == 0 => return None,
                "head" => Span::Lines(1, Some(lines)),
                _ => Span::Last(lines),
            };
            Some(vec![source(path, span, false)?])
        }
        ("sed", ["-n", script, path]) => script
            .split(';')
            .map(|range| {
                let range = range.trim().strip_suffix('p')?;
                let (start, end) = range.split_once(',').unwrap_or((range, range));
                let start: usize = start.parse().ok().filter(|line| *line > 0)?;
                let end = match end {
                    "$" => None,
                    end => Some(end.parse().ok().filter(|line| *line >= start)?),
                };
                source(path, Span::Lines(start, end), false)
            })
            .collect(),
        _ => None,
    }
}

/// `find [DIR] -name PATTERN [-type f|d]`.
fn path_search(
    args: &[String],
    locate: &dyn Fn(&str) -> Option<String>,
) -> Option<Map<String, Value>> {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let (directory, mut tests) = match args.as_slice() {
        [directory, rest @ ..] if !directory.starts_with('-') => (*directory, rest),
        rest => (".", rest),
    };
    let mut call = search("paths");
    // `find` matches files and directories unless `-type` says otherwise.
    call.insert("type".into(), json!("all"));
    while let [test, value, rest @ ..] = tests {
        match (*test, *value) {
            ("-name", pattern)
                if !call.contains_key("pattern") && !pattern.contains(['/', ';', '\\', '!']) =>
            {
                call.insert("pattern".into(), json!(pattern));
            }
            ("-type", "f") => {
                call.insert("type".into(), json!("file"));
            }
            ("-type", "d") => {
                call.insert("type".into(), json!("dir"));
            }
            _ => return None,
        }
        tests = rest;
    }
    if !tests.is_empty() || !call.contains_key("pattern") {
        return None;
    }
    set_scope(&mut call, &[directory], locate)?;
    Some(call)
}

/// A `grep` or `rg` call. `unquoted` reports that the command has no quotes, where `>` in the
/// pattern word would be a redirection.
fn text_search(
    program: &str,
    args: &[String],
    unquoted: bool,
    locate: &dyn Fn(&str) -> Option<String>,
) -> Option<Map<String, Value>> {
    let ripgrep = program == "rg";
    let mut call = search("text");
    let mut globs = Vec::new();
    let mut operands = Vec::new();
    let mut pattern = None;
    let (mut extended, mut literal, mut recursive) = (ripgrep, false, ripgrep);
    let mut context = None::<usize>;
    let mut args = args.iter().map(String::as_str);
    while let Some(arg) = args.next() {
        if let Some(long) = arg.strip_prefix("--").filter(|long| !long.is_empty()) {
            match long.split_once('=') {
                Some(("include", glob)) if !ripgrep => globs.push(glob.to_owned()),
                Some(("exclude", glob)) if !ripgrep => globs.push(format!("!{glob}")),
                Some(("exclude-dir", dir)) if !ripgrep => globs.push(format!("!**/{dir}/**")),
                None if long == "no-heading" && ripgrep => {}
                _ => return None,
            }
            continue;
        }
        let Some(flags) = arg.strip_prefix('-').filter(|flags| !flags.is_empty()) else {
            operands.push(arg);
            continue;
        };
        for (at, flag) in flags.char_indices() {
            // A flag that takes a value consumes the rest of the word, or the next word.
            let mut value = || match &flags[at + 1..] {
                "" => args.next(),
                attached => Some(attached),
            };
            match flag {
                'n' | 'H' | 'h' => {}
                's' | 'I' if !ripgrep => {}
                'r' | 'R' if !ripgrep => recursive = true,
                'E' if !ripgrep => extended = true,
                'F' => literal = true,
                'i' => {
                    call.insert("ignore_case".into(), json!(true));
                }
                'w' => {
                    call.insert("word".into(), json!(true));
                }
                'v' => {
                    call.insert("invert".into(), json!(true));
                }
                'l' => {
                    call.insert("output".into(), json!("files"));
                }
                'A' | 'B' | 'C' => {
                    let lines: usize = value()?.parse().ok()?;
                    context = Some(context.unwrap_or(0).max(lines));
                    break;
                }
                'e' if pattern.is_none() => {
                    pattern = Some(value()?);
                    break;
                }
                'g' if ripgrep => {
                    globs.push(value()?.to_owned());
                    break;
                }
                _ => return None,
            }
        }
    }
    let pattern = match pattern {
        Some(pattern) => pattern,
        None if operands.is_empty() => return None,
        None => operands.remove(0),
    };
    if pattern.is_empty() || expands(pattern) || (unquoted && pattern.contains(['>', '<'])) {
        return None;
    }
    if literal {
        call.insert("literal".into(), json!(true));
        call.insert("pattern".into(), json!(pattern));
    } else {
        let pattern = if ripgrep {
            pattern.to_owned()
        } else {
            rust_regex(pattern, extended)?
        };
        regex::Regex::new(&pattern).ok()?;
        call.insert("pattern".into(), json!(pattern));
    }
    if let Some(lines) = context {
        if lines > MAX_CONTEXT {
            return None;
        }
        call.insert("context".into(), json!(lines));
    }
    if !globs.is_empty() {
        if globs.iter().any(|glob| glob.contains(';')) {
            return None;
        }
        call.insert("glob".into(), json!(globs.join(";")));
    }
    if operands.is_empty() {
        // Without `-r`, `grep` with no file reads stdin.
        if !recursive {
            return None;
        }
        operands.push(".");
    }
    set_scope(&mut call, &operands, locate)?;
    Some(call)
}

fn search(action: &str) -> Map<String, Value> {
    Map::from_iter([("action".to_owned(), json!(action))])
}

/// Sets `path` unless the scope is the whole workspace, which is the default.
fn set_scope(
    call: &mut Map<String, Value>,
    operands: &[&str],
    locate: &dyn Fn(&str) -> Option<String>,
) -> Option<()> {
    let paths: Vec<String> = operands
        .iter()
        .map(|path| locate(path).filter(|path| !path.contains([';', ','])))
        .collect::<Option<_>>()?;
    if paths != ["."] {
        call.insert("path".into(), json!(paths.join(";")));
    }
    Some(())
}

/// Literal words of one stage, ignoring discarded or merged stderr.
fn words(stage: &str) -> Option<Vec<String>> {
    let stage = stage.replace(" 2>/dev/null", "").replace(" 2>&1", "");
    shlex::split(&stage).filter(|words| !words.is_empty())
}

/// `$NAME` and friends: `shlex` does not say whether single quotes protected them.
fn expands(word: &str) -> bool {
    word.as_bytes().windows(2).any(|pair| {
        pair[0] == b'$' && (pair[1].is_ascii_alphanumeric() || b"_{(@*#?!$-".contains(&pair[1]))
    })
}

/// A path operand with nothing the shell could have expanded or redirected.
fn literal_path(path: &str) -> Option<&str> {
    (!path.is_empty()
        && !path.starts_with('-')
        && !path.contains(['*', '?', '[', '{', '~', '$', '>', '<', '\\']))
    .then_some(path)
}

/// Rewrites a `grep` basic or extended (`-E`) pattern as a Rust regex. `None` for
/// back-references and escapes without one meaning in both.
fn rust_regex(pattern: &str, extended: bool) -> Option<String> {
    let mut out = String::with_capacity(pattern.len() + 8);
    let mut chars = pattern.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\\' => match chars.next()? {
                '<' | '>' => out.push_str(r"\b"),
                // Basic syntax writes these operators escaped; extended writes the literals so.
                op @ ('|' | '(' | ')' | '{' | '}' | '+' | '?') => {
                    if extended {
                        out.push('\\');
                    }
                    out.push(op);
                }
                class @ ('b' | 'B' | 'w' | 'W' | 's' | 'S') => out.extend(['\\', class]),
                meta @ ('.' | '*' | '[' | ']' | '^' | '$' | '\\' | '-') => {
                    out.extend(['\\', meta]);
                }
                plain if plain.is_ascii_punctuation() => out.push(plain),
                _ => return None,
            },
            '[' => {
                out.push('[');
                if chars.next_if_eq(&'^').is_some() {
                    out.push('^');
                }
                // A leading `]` is a member, and a backslash is never an escape in POSIX.
                if chars.next_if_eq(&']').is_some() {
                    out.push_str(r"\]");
                }
                loop {
                    match chars.next()? {
                        ']' => break,
                        '[' if chars.peek() == Some(&':') => {
                            out.push('[');
                            while let Some(member) = chars.next_if(|c| *c != ']') {
                                out.push(member);
                            }
                            out.push(chars.next()?);
                        }
                        member @ ('[' | '\\' | '&' | '~') => out.extend(['\\', member]),
                        member => out.push(member),
                    }
                }
                out.push(']');
            }
            // `grep` treats a brace that cannot open a repetition as text.
            '{' if extended && chars.peek().is_some_and(char::is_ascii_digit) => {
                out.push('{');
                while let Some(bound) = chars.next_if(|c| c.is_ascii_digit() || *c == ',') {
                    out.push(bound);
                }
                out.push(chars.next_if_eq(&'}')?);
            }
            '{' | '}' => out.extend(['\\', ch]),
            '|' | '(' | ')' | '+' | '?' if !extended => out.extend(['\\', ch]),
            // A leading `*` is text in basic syntax and undefined in extended.
            '*' if out.is_empty() => return None,
            _ => out.push(ch),
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests;
