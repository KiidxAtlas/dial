//! Recognizes a check that recomputes a saved result by a different reading of its input.
//!
//! The evidence is lexical, so anything it cannot place gets the review. `grep`, `awk` and inline
//! Python count as readings of the input; every other program must be plain shell plumbing, and a
//! script file may be the code that produced the result.
use std::sync::LazyLock;

use ast_grep_core::{Node, tree_sitter::StrDoc};
use ast_grep_language::{LanguageExt, SupportLang};
use regex::Regex;

use crate::agent::verify::checks;

/// Programs that neither interpret records nor write named files.
const PLUMBING: &[&str] = &[
    "cat", "cd", "cmp", "diff", "echo", "exit", "export", "false", "head", "ls", "mktemp",
    "printf", "rm", "set", "sort", "tail", "test", "trap", "true", "wc",
];
const SEARCHES: &[&str] = &["grep", "egrep", "fgrep"];
/// `grep` flags that take no value, so the next plain word is the pattern.
const SEARCH_FLAGS: &str = "EFPachinoqwx";
/// Fewer characters outside variables do not describe a record.
const MIN_PATTERN: usize = 3;
/// Standard modules; any other import could be the code under test.
const MODULES: &[&str] = &[
    "collections",
    "csv",
    "datetime",
    "glob",
    "itertools",
    "json",
    "math",
    "os",
    "pathlib",
    "re",
    "sys",
];

/// How a check picks values out of its input.
#[derive(Debug, Default)]
pub(super) struct Reading {
    /// Search patterns and separators, without the variables inside them.
    patterns: Vec<String>,
    /// Whether it picks fields by position (`$3`, `split()[2]`).
    positional: bool,
    /// Whether those fields may be delimited by anything but whitespace.
    separated: bool,
}

type BashNode<'r> = Node<'r, StrDoc<SupportLang>>;

/// How `command` rereads all `inputs` to compare them with all `outputs`; `None` when it is not
/// such a check.
pub(super) fn reading(command: &str, inputs: &[&str], outputs: &[String]) -> Option<Reading> {
    let source = checks::without_displayed_text(command);
    if inputs.is_empty()
        || outputs.is_empty()
        || !inputs.iter().all(|path| checks::names_path(&source, path))
    {
        return None;
    }
    let ast = SupportLang::Bash.ast_grep(command);
    let root = ast.root();
    if root.get_inner_node().has_error() {
        return None;
    }
    let functions = functions(&root)?;
    let names_output = |text: &str| outputs.iter().any(|path| text.contains(path.as_str()));
    let mut compared = Vec::new();
    let mut found = Reading::default();
    for node in root.dfs() {
        match node.kind().as_ref() {
            "test_command" => compared.push(node.text().into_owned()),
            "file_redirect" if !node.text().starts_with('<') && names_output(&node.text()) => {
                return None;
            }
            "command" => {
                let name = node.field("name")?.text().into_owned();
                let name = name.rsplit('/').next().unwrap_or(&name);
                if SEARCHES.contains(&name) && looks_up_row(&node, outputs) {
                    compared.push(node.text().into_owned());
                } else if SEARCHES.contains(&name) {
                    found.patterns.push(input_pattern(&node, inputs)?);
                } else if matches!(name, "awk" | "gawk") {
                    awk_reading(&node, &mut found)?;
                } else if matches!(name, "python" | "python3") {
                    let code = inline_python(&node)?;
                    python_reading(&code, &mut found)?;
                    if checks::asserts_on_mismatch(&code) {
                        compared.push(code);
                    }
                } else if functions.iter().any(|function| function == name) {
                    // The commands in its body are read where it is defined.
                } else if !PLUMBING.contains(&name) || (name == "rm" && names_output(&node.text()))
                {
                    return None;
                } else if matches!(name, "diff" | "cmp" | "test") {
                    compared.push(node.text().into_owned());
                }
            }
            _ => {}
        }
    }
    let all_compared = outputs
        .iter()
        .all(|path| compared.iter().any(|text| checks::names_path(text, path)));
    (all_compared && (found.positional || !found.patterns.is_empty())).then_some(found)
}

/// The functions a check defines. `None` when one replaces a program this module interprets, or
/// is never called from outside its own body, so what it reads may never run.
fn functions(root: &BashNode) -> Option<Vec<String>> {
    let mut names = Vec::new();
    for function in root
        .dfs()
        .filter(|node| node.kind() == "function_definition")
    {
        let name = function.field("name")?.text().into_owned();
        let body = function.range();
        let called = root.dfs().any(|node| {
            node.kind() == "command"
                && !body.contains(&node.range().start)
                && node
                    .field("name")
                    .is_some_and(|called| called.text() == name)
        });
        let known = PLUMBING.contains(&name.as_str())
            || SEARCHES.contains(&name.as_str())
            || matches!(name.as_str(), "awk" | "gawk" | "python" | "python3");
        if known || !called || names.contains(&name) {
            return None;
        }
        names.push(name);
    }
    Some(names)
}

fn arguments(command: &BashNode) -> Vec<String> {
    command
        .field_children("argument")
        .map(|arg| arg.text().into_owned())
        .collect()
}

fn unquoted(word: &str) -> &str {
    word.trim_matches(['"', '\''])
}

/// Whether `word` can name an input: by path, through a variable, or as a glob after a `cd`.
fn input_word(word: &str, inputs: &[&str]) -> bool {
    word.starts_with(['$', '*']) || inputs.iter().any(|path| checks::names_path(word, path))
}

/// The pattern of a `grep` over an input it names or receives from `cat`, without the variables
/// inside the pattern.
fn input_pattern(search: &BashNode, inputs: &[&str]) -> Option<String> {
    static VARIABLE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\$(?:\{[^}]*\}|\w+)").expect("valid variable pattern"));
    let words = arguments(search);
    let mut words = words
        .iter()
        .skip_while(|word| {
            word.strip_prefix('-').is_some_and(|flags| {
                !flags.is_empty() && flags.chars().all(|flag| SEARCH_FLAGS.contains(flag))
            })
        })
        .map(|word| unquoted(word));
    let pattern = words.next().filter(|word| !word.starts_with('-'))?;
    let mut files = words.peekable();
    if files.peek().is_none() {
        // `cat FILES | grep PATTERN`: exactly the inputs, unfiltered.
        let upstream = search.prev().and_then(|pipe| pipe.prev())?;
        if search.parent()?.kind() != "pipeline"
            || upstream.kind() != "command"
            || upstream.field("name")?.text() != "cat"
            || upstream.prev().is_some()
        {
            return None;
        }
        let read = arguments(&upstream);
        if read.is_empty() || !read.iter().all(|file| input_word(unquoted(file), inputs)) {
            return None;
        }
    } else if !files.all(|file| input_word(file, inputs)) {
        return None;
    }
    let pattern = VARIABLE.replace_all(pattern, "").into_owned();
    (pattern.chars().count() >= MIN_PATTERN).then_some(pattern)
}

/// `grep -qx "$period,$level,$count" summary.csv`: whether the saved result holds exactly the row
/// the check computed.
fn looks_up_row(search: &BashNode, outputs: &[String]) -> bool {
    let words = arguments(search);
    let flags: Vec<_> = words
        .iter()
        .take_while(|word| word.starts_with('-'))
        .collect();
    let [row, file] = &words[flags.len()..] else {
        return false;
    };
    flags
        .iter()
        .all(|flag| flag[1..].chars().all(|c| "Fqx".contains(c)))
        && flags.iter().any(|flag| flag.contains('x'))
        && !row.starts_with('\'')
        && row.contains('$')
        && outputs.iter().any(|path| checks::names_path(file, path))
}

/// `None` when the program can write or run something, or comes from a file.
fn awk_reading(command: &BashNode, found: &mut Reading) -> Option<()> {
    static UNSAFE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"print[^;}\n]*[>|]|\bsystem\s*\(|\bgetline\b"#).expect("valid awk pattern")
    });
    static MATCH: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"/((?:\\.|[^/\n])+)/").expect("valid awk regex pattern"));
    /// `$3 ~ /^\[(A|B)\]$/` compares a whole field with fixed values, like `$3 == "[A]"`.
    /// Wildcards or an open end could match text inside the field.
    static FIELD_VALUE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(\$[1-9]\d*)\s*~\s*/\^(?:\\[^\w\s]|[\w:,-]",
            r"|\((?:\\[^\w\s]|[\w:,|-])+\))+\$/",
        ))
        .expect("valid awk field comparison pattern")
    });
    let words = arguments(command);
    let mut remaining = words.iter().map(|word| unquoted(word));
    let program = loop {
        match remaining.next()? {
            "-v" => {
                remaining.next()?;
            }
            "-F" => found.patterns.push(remaining.next()?.to_owned()),
            flag if flag.starts_with("-F") => {
                found.patterns.push(unquoted(&flag[2..]).to_owned());
            }
            flag if flag.starts_with('-') => return None,
            program => break program,
        }
    };
    if UNSAFE.is_match(program) {
        return None;
    }
    found.positional |= picks_fields(program);
    found.separated |= words
        .iter()
        .any(|word| word.contains("-F") || word.contains("FS"))
        || program.contains("FS")
        || program.contains("split(");
    let program = FIELD_VALUE.replace_all(program, "$1");
    found.patterns.extend(
        MATCH
            .captures_iter(&program)
            .map(|pattern| pattern[1].to_owned()),
    );
    Some(())
}

/// The code of `python3 - <<EOF` or `python3 -c CODE`, never of a script file.
fn inline_python(command: &BashNode) -> Option<String> {
    match arguments(command).as_slice() {
        [flag, code] if flag == "-c" => Some(unquoted(code).to_owned()),
        rest if rest.is_empty() || rest == ["-"] => command
            .parent()
            .filter(|parent| parent.kind() == "redirected_statement")?
            .dfs()
            .find(|node| node.kind() == "heredoc_body")
            .map(|body| body.text().into_owned()),
        _ => None,
    }
}

/// `None` when the code writes, runs another program or imports anything but standard modules.
fn python_reading(code: &str, found: &mut Reading) -> Option<()> {
    static UNSAFE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r#"\bwrite|,\s*(?:mode\s*=\s*)?['"][rbt]*[wax+]|\b(?:exec|eval|compile|__import__)\s*\("#,
            r"|\bos\.(?:system|popen|exec|spawn|remove|rename|replace|unlink)|\bunlink\b",
        ))
        .expect("valid python side effect pattern")
    });
    static IMPORT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?m)(?:^|;)\s*(?:from\s+(\S+)\s+import|import\s+([^;\n#]+))")
            .expect("valid import pattern")
    });
    static LITERAL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?:\bre\.\w+|\.(?:r?split|r?partition|startswith|endswith|r?find|r?index|count))",
            r#"\(\s*[rbf]*(?:'([^'\n]+)'|"([^"\n]+)")"#,
            r#"|(?:'([^'\n]+)'|"([^"\n]+)")\s+(?:not\s+)?in\b"#,
        ))
        .expect("valid python reading pattern")
    });
    static SPLIT: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"split\(|partition\(").expect("valid split pattern"));
    static WHITESPACE_SPLIT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"\.r?split\(\s*(?:\)|None\b|'\s+'|"\s+")"#)
            .expect("valid whitespace split pattern")
    });
    if UNSAFE.is_match(code) {
        return None;
    }
    for import in IMPORT.captures_iter(code) {
        let names = import.get(1).or_else(|| import.get(2))?.as_str();
        if !names.split(',').all(|name| {
            let module = name.split_whitespace().next().unwrap_or_default();
            MODULES.contains(&module.split('.').next().unwrap_or_default())
        }) {
            return None;
        }
    }
    found.positional |= picks_fields(code);
    // Without its splits on whitespace, any split left has a separator of its own.
    found.separated |= SPLIT.is_match(&WHITESPACE_SPLIT.replace_all(code, ""));
    found
        .patterns
        .extend(LITERAL.captures_iter(code).filter_map(|captures| {
            captures
                .iter()
                .skip(1)
                .flatten()
                .next()
                .map(|literal| literal.as_str().to_owned())
        }));
    Some(())
}

fn picks_fields(code: &str) -> bool {
    static FIELD: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\$(?:[1-9]|NF\b)|\.r?(?:split|partition)\(|\bcut\s+-")
            .expect("valid field pattern")
    });
    /// `split('\n')` separates lines, not fields. Recorded work is JSON, so quotes and the
    /// backslash may be escaped.
    static LINES: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"\.r?split\(\s*\\?['"]\\{1,2}n\\?['"]\s*\)"#)
            .expect("valid line split pattern")
    });
    FIELD.is_match(&LINES.replace_all(code, ""))
}

/// Whether `reading` differs from the work that produced `outputs`, which must be on record: no
/// literal text of its patterns appears there, and only one of the two picks the same kind of field
/// by position.
pub(super) fn unshared(reading: &Reading, work: &[String], outputs: &[String]) -> bool {
    /// Character classes, repeat counts and escapes say how to match, not which text.
    static SYNTAX: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\[\^?\]?[^\]]*\]|\{[\d,]*\}|\\.").expect("valid regex syntax pattern")
    });
    static LITERAL: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"[\p{L}\p{N}]+").expect("valid literal pattern"));
    /// Text cut at a visible separator (`split('] ')`) is not a whitespace field. A separator with
    /// an escape is left in place, as it may be whitespace.
    static OTHER_SPLIT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r#"\.r?(?:split|partition)\(\s*(?:\\?"[^"\\]*[^\s"\\][^"\\]*\\?""#,
            r"|'[^'\\]*[^\s'\\][^'\\]*')",
        ))
        .expect("valid separator split pattern")
    });
    outputs
        .iter()
        .all(|path| work.iter().any(|code| code.contains(path.as_str())))
        && !(reading.positional
            && work.iter().any(|code| {
                if reading.separated {
                    picks_fields(code)
                } else {
                    picks_fields(&OTHER_SPLIT.replace_all(code, ""))
                }
            }))
        && reading.patterns.iter().all(|pattern| {
            // Splitting on spaces is a field read, which the line above already compared.
            if reading.positional && pattern.trim().is_empty() {
                return true;
            }
            let text = SYNTAX.replace_all(pattern, " ");
            !work.iter().any(|code| {
                code.contains(pattern.as_str())
                    || LITERAL
                        .find_iter(&text)
                        .any(|literal| code.contains(literal.as_str()))
            })
        })
}
