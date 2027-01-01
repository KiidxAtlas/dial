//! Whether a zero exit from a shell check proves that the checks inside it passed.
//!
//! A single aggregate exit status says nothing about a step whose failure bash discards. Rather
//! than whitelist one accepted script shape, this walks the tree-sitter syntax tree and applies
//! the rules bash itself uses to propagate a failure to the exit status:
//!
//! * `set -e` / `set -o pipefail` state, tracked statement by statement (a `set` that only
//!   sometimes runs, or runs in a subshell or pipeline stage, is treated as unknown);
//! * a pipeline reports its last stage unless `pipefail` is on; stages that only read or filter
//!   text (`cat f | grep -q x`) cannot hide a failing check because the filter sees no input;
//! * `a || exit 1` and `a || { echo why; exit 1; }` guard `a`; `a || true` or `a || echo` hide it;
//! * `!` turns a crashing command into a success outside `if`/`while` conditions, except before one
//!   plain search or file test, where it equals `if grep …; then exit 1; fi`;
//! * `if`/`while` conditions are control flow, not swallowed failures;
//! * a trailing display (`…; echo done`) reports its own zero unless earlier work exits on
//!   failure (`set -e` or a guard);
//! * a check statement before the last one counts only when its failure stops the script;
//! * `check; rc=$?; cleanup; exit $rc` reports the check's own status; between the two, the script
//!   may also print a message that depends on `$rc`;
//! * `check || fail=1` guards `check` when the script ends by requiring `$fail` to be 0
//!   ([`failure_flag`]).
//!
//! Plain sequencing of setup steps (`make; ./run_tests`) stays lenient: the final check observes
//! the resulting state. Unparseable pipelines fail closed.

use ast_grep_core::{Node, tree_sitter::StrDoc};
use ast_grep_language::{LanguageExt, SupportLang};

type BashNode<'r> = Node<'r, StrDoc<SupportLang>>;

/// Why a zero exit does not establish that the check passed; each maps to one concrete fix.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::agent) enum Mask {
    /// The script ends with a display command after unguarded work.
    TrailingDisplay,
    /// A working pipeline stage before the last one, without `pipefail`.
    Pipeline,
    /// `check || true` / `check || echo …`.
    Or,
    /// `! check` outside a condition, unless it is a plain [`absence_test`].
    Negated,
    /// Work started in the background.
    Background,
    /// `set -e`/`pipefail` placed where it may not apply.
    MisplacedSet,
    /// An earlier check whose failure does not stop the script.
    Unchecked,
    /// The command could not be parsed.
    Unparsed,
}

/// Programs whose failure cannot hide a failed check: they only show, set up or pace.
const NON_WORK: &[&str] = &[
    "cat", "head", "tail", "ls", "wc", "stat", "file", "echo", "printf", "pwd", "du", "xxd", "od",
    "hexdump", "tree", "realpath", "readlink", "true", ":", "less", "more", "nl", "cd", "pushd",
    "popd", "set", "export", "local", "declare", "typeset", "readonly", "unset", "shift", "sleep",
    "date", "exit", "source", ".", "column", "basename", "dirname", "env", "printenv", "which",
    "type", "hash", "umask", "trap", "wait",
];

/// Text filters: as an upstream pipeline stage, their failure only empties or truncates the
/// stream, which the downstream check then sees.
const FILTERS: &[&str] = &[
    "grep",
    "egrep",
    "fgrep",
    "rg",
    "sed",
    "awk",
    "gawk",
    "cut",
    "sort",
    "uniq",
    "tr",
    "jq",
    "tee",
    "base64",
    "sha256sum",
    "sha1sum",
    "md5sum",
    "strings",
    "rev",
    "fold",
    "paste",
    "comm",
    "expand",
];

/// Commands that may run between saving a check's status and exiting with it.
const CLEANUP: &[&str] = &[
    "rm", "rmdir", "mv", "cp", "kill", "pkill", "cat", "head", "tail", "ls", "echo", "date",
    "sleep", "cd", "popd", "true", ":",
];

pub(in crate::agent) fn masking(command: &str) -> Option<Mask> {
    let ast = SupportLang::Bash.ast_grep(command);
    let root = ast.root();
    if root.get_inner_node().has_error() {
        // A pipe we cannot place could be hiding a failure; otherwise the exit status stands.
        return command.contains('|').then_some(Mask::Unparsed);
    }
    let scripts = asserting_scripts(&root);
    let items = statements(&root);
    let flag = failure_flag(&root, &items);
    let mut shell = Shell {
        errexit: false,
        pipefail: false,
        scripts: &scripts,
        flag: flag.as_deref(),
    };
    let reported = saved_status(&items, &scripts).unwrap_or(items.len());
    shell.block(&items[..reported], Pos::default(), false).err()
}

/// An aggregate nonzero status may belong to inspection after the work. This is
/// attribution only: neither syntax nor printed success proves a pass.
pub(in crate::agent) fn trailing_inspection(command: &str) -> Option<TrailingInspection> {
    if !command.contains([';', '\n', '&', '|']) {
        return None;
    }
    let ast = SupportLang::Bash.ast_grep(command);
    let root = ast.root();
    // A diagnostic on a failure branch (check || cat log) does not put the
    // original failure in doubt. Don't guess across nested checks either.
    if root.get_inner_node().has_error()
        || root.dfs().any(|n| {
            matches!(
                n.kind().as_ref(),
                "||" | "negated_command"
                    | "test_command"
                    | "command_substitution"
                    | "function_definition"
            )
        })
        || saved_status(&statements(&root), &[]).is_some()
    {
        return None;
    }
    let mut inspection = None;
    for cmd in commands(&root).rev() {
        let name = launched(&cmd);
        match name.as_str() {
            "cat" | "head" | "tail" | "ls" | "wc" | "stat" | "file" | "ps" | "pgrep" | "tr"
            | "cut" | "sort" | "uniq" => {
                inspection.get_or_insert(TrailingInspection::Other);
            }
            "grep" | "rg"
                if !cmd.field_children("argument").any(|arg| {
                    let text = arg.text();
                    matches!(text.as_ref(), "--quiet" | "--silent")
                        || (text.starts_with('-') && !text.starts_with("--") && text.contains('q'))
                }) =>
            {
                // Only a plain sequence reports grep's status unconditionally. With
                // `&&`, `set -e`, or a pipeline the failing stage remains unknown.
                inspection.get_or_insert_with(|| match statements(&root).as_slice() {
                    [(work, false), (last, false)]
                        if work.kind() == "command" && last.range() == cmd.range() =>
                    {
                        TrailingInspection::Search
                    }
                    _ => TrailingInspection::Other,
                });
            }
            "echo" | "printf" | "true" | ":" | "rm" | "rmdir" => (),
            _ if NON_WORK.contains(&name.as_str()) => return None,
            _ => return inspection,
        }
    }
    None
}

pub(in crate::agent) enum TrailingInspection {
    Search,
    Other,
}

/// Programs a shown check may pipe its output into without losing the failure it printed.
const PASS_THROUGH: &[&str] = &["tail", "cat", "tee"];

/// For a command whose zero exit is masked by its layout (a later command, a pipe, a late `set`):
/// whether every check in it prints its failure where the caller sees it. Silent checks (`test`,
/// `[[ … ]]`, `grep`, `cmp -s`), unknown programs, redirected or captured output and statuses the
/// command discards on purpose (`|| true`, `!`, `&`) all answer no.
pub(in crate::agent) fn failure_would_print(command: &str) -> bool {
    if !matches!(
        masking(command),
        Some(Mask::TrailingDisplay | Mask::Pipeline | Mask::Unchecked | Mask::MisplacedSet)
    ) {
        return false;
    }
    let ast = SupportLang::Bash.ast_grep(command);
    let root = ast.root();
    let scripts = asserting_scripts(&root);
    // With errexit, a zero exit already rules out failure of simple foreground
    // preparation commands. A later `cmp ... && echo ...; rm ...` can still
    // hide a mismatch, so inspect its output without awarding a passing check.
    let mut protected_setup = std::collections::HashSet::new();
    let mut shell = Shell {
        errexit: false,
        pipefail: false,
        scripts: &scripts,
        flag: None,
    };
    for (node, background) in statements(&root) {
        let cmd = body(node.clone());
        if background || cmd.kind() != "command" {
            break;
        }
        if program(&cmd) == "set" {
            if shell.set(&cmd, Pos::default()).is_err() {
                break;
            }
        } else if shell.errexit && !claimed(&node, &scripts) {
            protected_setup.insert(cmd.node_id());
        }
    }
    let within = |node: &BashNode, kind: &str| node.ancestors().any(|a| a.kind() == kind);
    if root
        .dfs()
        .any(|n| n.kind() == "test_command" && !within(&n, "variable_assignment"))
    {
        return false;
    }
    let mut checks = 0;
    for found in commands(&root) {
        let name = launched(&found);
        if prints_failure(&found, &name, &scripts, command) {
            if !output_reaches_caller(&found) {
                return false;
            }
            checks += 1;
        } else if !within(&found, "variable_assignment")
            && !protected_setup.contains(&found.node_id())
            && !NON_WORK.contains(&name.as_str())
            && !CLEANUP.contains(&name.as_str())
            && !matches!(
                name.as_str(),
                "tee" | "mkdir" | "touch" | "chmod" | "mktemp"
            )
        {
            return false;
        }
    }
    checks > 0
}

/// Whether `command` is a comparison, test runner or inline assertion that reports a mismatch.
fn prints_failure(command: &BashNode, name: &str, scripts: &[String], source: &str) -> bool {
    let silent = command
        .field_children("argument")
        .any(|arg| matches!(arg.text().as_ref(), "-s" | "--silent" | "--quiet"));
    match name {
        "diff" => true,
        "cmp" => !silent,
        _ if super::runs_tests(&command.text()) => true,
        _ if name.starts_with("python") || name == "node" => {
            // An explicit exit can fail without a word, unlike an assertion or exception.
            let whole = command.parent().map_or_else(
                || command.text().into_owned(),
                |parent| {
                    if parent.kind() == "redirected_statement" {
                        parent.text().into_owned()
                    } else {
                        command.text().into_owned()
                    }
                },
            );
            (super::asserts_on_mismatch(&whole) || claimed(command, scripts))
                && !source.contains("exit(")
        }
        _ => false,
    }
}

/// Whether nothing around `command` captures, redirects or filters what it prints.
fn output_reaches_caller(command: &BashNode) -> bool {
    let end = command.range().end;
    command
        .ancestors()
        .all(|around| match around.kind().as_ref() {
            "command_substitution" | "process_substitution" | "variable_assignment" => false,
            "redirected_statement" | "pipeline" => {
                let redirected = around.children().any(|n| {
                    n.kind() == "file_redirect" && {
                        let text = n.text();
                        !text.starts_with('<') && !text.ends_with(">&1") && !text.ends_with(">&2")
                    }
                });
                !redirected
                    && commands(&around)
                        .filter(|later| later.range().start >= end)
                        .all(|later| PASS_THROUGH.contains(&launched(&later).as_str()))
            }
            _ => true,
        })
}

#[derive(Clone, Copy)]
struct Shell<'s> {
    errexit: bool,
    pipefail: bool,
    /// Files this command wrote that contain assertions; running one is a check.
    scripts: &'s [String],
    /// The variable that records failures for the script's final status ([`failure_flag`]).
    flag: Option<&'s str>,
}

#[derive(Clone, Copy, Default)]
struct Pos {
    /// The node may not run (right of `&&`/`||`, an `if` body, a pipeline stage): a `set` there
    /// leaves the shell options unknown.
    conditional: bool,
    /// The status is consumed as control flow (`if`/`while` condition, left of `&&`/`||`).
    condition: bool,
}

impl Pos {
    fn conditional(self) -> Self {
        Self {
            conditional: true,
            ..self
        }
    }
    fn condition(self) -> Self {
        Self {
            condition: true,
            ..self
        }
    }
}

/// Statements of a block, each flagged when followed by `&`.
fn statements<'r>(parent: &BashNode<'r>) -> Vec<(BashNode<'r>, bool)> {
    let mut out: Vec<(BashNode<'r>, bool)> = Vec::new();
    for child in parent.children() {
        match child.kind().as_ref() {
            "&" => {
                if let Some(last) = out.last_mut() {
                    last.1 = true;
                }
            }
            "comment" => {}
            _ if child.is_named() => out.push((child, false)),
            _ => {}
        }
    }
    out
}

fn program(command: &BashNode) -> String {
    command
        .field("name")
        .map(|name| {
            let text = name.text();
            text.rsplit('/').next().unwrap_or(&text).to_owned()
        })
        .unwrap_or_default()
}

/// The program whose failure `command` reports: `env [options] [NAME=value]... PROGRAM` runs
/// PROGRAM, while a bare `env` only prints. Empty when the launch cannot be read (`env -S`, an
/// unknown option), which no list above contains, so it counts as work.
fn launched(command: &BashNode) -> String {
    let name = program(command);
    if name != "env" {
        return name;
    }
    let words: Vec<String> = command
        .field_children("argument")
        .map(|arg| arg.text().into_owned())
        .collect();
    let mut words = words.iter().map(String::as_str);
    let mut options = true;
    while let Some(word) = words.next() {
        match word {
            "--" if options => options = false,
            "-" | "-i" | "-0" | "-v" | "--ignore-environment" | "--null" | "--debug" if options => {
            }
            "-u" | "-C" | "-P" | "--unset" | "--chdir" if options => {
                words.next();
            }
            _ if options && (word.starts_with("--unset=") || word.starts_with("--chdir=")) => {}
            _ if options && word.starts_with('-') => return String::new(),
            _ if word.split_once('=').is_some_and(|(key, _)| {
                !key.is_empty() && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            }) =>
            {
                options = false;
            }
            _ => {
                let launched = word.rsplit('/').next().unwrap_or(word);
                // A nested `env` may launch anything.
                return if launched == "env" {
                    String::new()
                } else {
                    launched.to_owned()
                };
            }
        }
    }
    name
}

fn commands<'r>(node: &BashNode<'r>) -> impl DoubleEndedIterator<Item = BashNode<'r>> {
    let mut all: Vec<_> = node.dfs().filter(|n| n.kind() == "command").collect();
    if node.kind() == "command" && all.is_empty() {
        all.push(node.clone());
    }
    all.into_iter()
}

/// Whether failure of anything in `node` could matter: it runs a program that is not a display,
/// setup or control builtin, or a `[[ … ]]` comparison.
fn is_work(node: &BashNode) -> bool {
    node.dfs().any(|n| n.kind() == "test_command")
        || commands(node).any(|c| !NON_WORK.contains(&launched(&c).as_str()))
}

/// Whether every program in an upstream pipeline stage only reads or filters text.
fn filter_only(node: &BashNode) -> bool {
    !node.dfs().any(|n| n.kind() == "test_command")
        && commands(node).all(|c| {
            let name = launched(&c);
            NON_WORK.contains(&name.as_str()) || FILTERS.contains(&name.as_str())
        })
}

fn body<'r>(node: BashNode<'r>) -> BashNode<'r> {
    if node.kind() == "redirected_statement" {
        node.field("body").unwrap_or(node)
    } else {
        node
    }
}

/// Diagnostics on a failure path are not independent checks. Restrict the exemption to
/// simple commands: no early exit, background work, or concealed pipeline in a substitution.
fn diagnostic(node: &BashNode) -> bool {
    let cmd = body(node.clone());
    cmd.kind() == "command"
        && matches!(
            program(&cmd).as_str(),
            "echo" | "printf" | "cat" | "head" | "tail" | "diff" | "cmp"
        )
        && !node
            .dfs()
            .any(|n| matches!(n.kind().as_ref(), "pipeline" | "&"))
        && commands(node).all(|c| {
            c.node_id() == cmd.node_id()
                || matches!(program(&c).as_str(), "echo" | "printf" | "cat")
        })
}

/// Bash keeps only the low byte of a literal exit status, so `exit 256` is success.
/// A diagnostic group must terminate with an actual `exit`, not just report a failure
/// which could be overwritten by a later statement.
fn is_guard(node: &BashNode) -> bool {
    let node = body(node.clone());
    match node.kind().as_ref() {
        "command" => match node.field("name").as_ref().map(|n| n.text()).as_deref() {
            Some("false") => true,
            Some("exit" | "return") => {
                node.field_children("argument").count() == 1
                    && node
                        .field("argument")
                        .and_then(|arg| arg.text().parse::<i64>().ok())
                        .is_some_and(|code| code % 256 != 0)
            }
            _ => false,
        },
        "compound_statement" => {
            let inner = statements(&node);
            inner.split_last().is_some_and(|((last, bg), rest)| {
                !bg && last.kind() == "command"
                    && program(last) == "exit"
                    && is_guard(last)
                    && rest.iter().all(|(s, bg)| !bg && diagnostic(s))
            })
        }
        _ => false,
    }
}

/// A comparison of captured output cannot detect that its producer failed after
/// writing that output. Don't discard a masked pipeline supplying a check operand.
fn captured_operand(statement: &BashNode, later: &[(BashNode, bool)], scripts: &[String]) -> bool {
    statement.kind() == "variable_assignment"
        && statement
            .dfs()
            .any(|n| n.kind() == "pipeline" && !filter_only(&n))
        && statement.field("name").is_some_and(|name| {
            later.iter().any(|(check, _)| {
                claimed(check, scripts)
                    && check
                        .dfs()
                        .any(|n| n.kind() == "variable_name" && n.text() == name.text())
            })
        })
}

/// The variable of a script that runs `check || fail=1` and ends with `[ $fail = 0 ]` or
/// `exit $fail`. `None` unless a recorded failure always reaches that ending: the variable is set to
/// 0 once, first, and otherwise only to 1, never in a subshell or pipeline stage (where the value
/// is lost), and nothing else can write it or leave early with success.
fn failure_flag(root: &BashNode, items: &[(BashNode, bool)]) -> Option<String> {
    let (ending, false) = items.last()? else {
        return None;
    };
    let assignments: Vec<_> = root
        .dfs()
        .filter(|n| n.kind() == "variable_assignment")
        .collect();
    let name = assignments.iter().find_map(|assignment| {
        let name = assignment.field("name")?.text().into_owned();
        (assignment.text() == format!("{name}=1") && requires_zero(ending, &name)).then_some(name)
    })?;
    let mut writes = 0;
    for assignment in assignments
        .iter()
        .filter(|n| n.field("name").is_some_and(|n| n.text() == name.as_str()))
    {
        let kept = !assignment.ancestors().any(|around| {
            matches!(
                around.kind().as_ref(),
                "subshell" | "pipeline" | "command_substitution" | "process_substitution"
            )
        });
        let expected = if writes == 0 { 0 } else { 1 };
        if !kept || assignment.text() != format!("{name}={expected}") {
            return None;
        }
        // `fail=0` in a loop would clear a failure recorded by the previous pass.
        if writes == 0
            && !assignment
                .ancestors()
                .all(|around| matches!(around.kind().as_ref(), "list" | "program"))
        {
            return None;
        }
        writes += 1;
    }
    let source = root.text();
    let count = |pattern: String| {
        regex::Regex::new(&pattern).map_or(usize::MAX, |found| found.find_iter(&source).count())
    };
    // Any other mention (`read fail`, `${fail:=0}`, `((fail=0))`) might write it.
    let reads = count(format!(r"\$(?:{name}\b|\{{{name}\}})"));
    let known = count(format!(r"\b{name}\b")) == writes + reads;
    let leaves = root.dfs().any(|n| {
        n.kind() == "function_definition"
            || n.kind() == "command"
                && match program(&n).as_str() {
                    "eval" | "exec" | "source" | "." | "trap" => true,
                    "exit" | "return" => !is_guard(&n) && !(n.node_id() == ending.node_id()),
                    _ => false,
                }
    });
    (known && !leaves).then_some(name)
}

/// Whether `node` succeeds only if `$name` is 0.
fn requires_zero(node: &BashNode, name: &str) -> bool {
    match node.kind().as_ref() {
        "list" => {
            let items: Vec<_> = node.children().filter(|n| n.kind() != "comment").collect();
            let [left, operator, right] = items.as_slice() else {
                return false;
            };
            match operator.kind().as_ref() {
                "&&" => requires_zero(left, name) || requires_zero(right, name),
                "||" => requires_zero(left, name) && is_guard(right),
                _ => false,
            }
        }
        "command" if program(node) == "exit" => {
            let words: Vec<_> = node
                .field_children("argument")
                .map(|arg| arg.text().trim_matches('"').to_owned())
                .collect();
            words == [format!("${name}")] || words == [format!("${{{name}}}")]
        }
        _ => {
            let text = node.text();
            let words: Vec<_> = text.split_whitespace().collect();
            let at = usize::from(matches!(words.first(), Some(&("[" | "[[" | "test")))) + 1;
            tests_status(node, name)
                && matches!(words.get(at), Some(&("=" | "==" | "-eq")))
                && words.get(at + 1) == Some(&"0")
        }
    }
}

/// `fail=1`, alone or in a group that otherwise only reports the failure.
fn records_failure(node: &BashNode, flag: Option<&str>) -> bool {
    let Some(flag) = flag else {
        return false;
    };
    let records =
        |n: &BashNode| n.kind() == "variable_assignment" && n.text() == format!("{flag}=1");
    if node.kind() != "compound_statement" {
        return records(node);
    }
    let inner = statements(node);
    inner.iter().any(|(s, _)| records(s))
        && inner
            .iter()
            .all(|(s, bg)| !bg && (records(s) || diagnostic(s)))
}

/// `[ $p = total ] && end=9999` chooses a value for later work, as an `if` would. When no later
/// command or test uses the value, the comparison may be a check whose result is dropped.
fn selects_value(statement: &BashNode, later: &[(BashNode, bool)]) -> bool {
    if statement.kind() != "list" {
        return false;
    }
    let items: Vec<_> = statement
        .children()
        .filter(|n| n.kind() != "comment")
        .collect();
    let [test, operator, chosen] = items.as_slice() else {
        return false;
    };
    let Some(name) = chosen.field("name").filter(|_| {
        test.kind() == "test_command"
            && operator.kind() == "&&"
            && chosen.kind() == "variable_assignment"
    }) else {
        return false;
    };
    later
        .iter()
        .flat_map(|(s, _)| s.dfs().collect::<Vec<_>>())
        .any(|n| {
            (n.kind() == "test_command"
                || n.kind() == "command" && !NON_WORK.contains(&launched(&n).as_str()))
                && n.dfs().any(|v| {
                    v.kind() == "variable_name"
                        && v.text() == name.text()
                        && v.parent().is_some_and(|p| {
                            matches!(p.kind().as_ref(), "simple_expansion" | "expansion")
                        })
                })
        })
}

/// `exit` or `exit $?` after the check: it passes the previous status through.
fn transparent(node: &BashNode) -> bool {
    let node = body(node.clone());
    node.kind() == "command"
        && program(&node) == "exit"
        && node
            .field("argument")
            .is_none_or(|arg| arg.text() == "$?" || arg.text() == "\"$?\"")
}

/// For a script ending `check; rc=$?; cleanup; exit $rc`, how many leading statements decide its
/// status: everything through `check`. `None` unless nothing between the capture and the exit can
/// leave early, replace the saved status, or is itself a check whose failure would be lost.
fn saved_status(items: &[(BashNode, bool)], scripts: &[String]) -> Option<usize> {
    let ((exit, false), rest) = items.split_last()? else {
        return None;
    };
    if exit.kind() != "command"
        || program(exit) != "exit"
        || exit.field_children("argument").count() != 1
    {
        return None;
    }
    let argument = exit.field("argument")?.text().into_owned();
    let argument = argument
        .strip_prefix('"')
        .and_then(|inner| inner.strip_suffix('"'))
        .unwrap_or(&argument);
    let name = argument.strip_prefix('$')?;
    let name = name
        .strip_prefix('{')
        .and_then(|inner| inner.strip_suffix('}'))
        .unwrap_or(name);
    let capture = rest.iter().rposition(|(node, background)| {
        !background
            && node.kind() == "variable_assignment"
            && node.field("name").is_some_and(|n| n.text() == name)
            && node
                .field("value")
                .is_some_and(|v| matches!(v.text().as_ref(), "$?" | "\"$?\""))
    })?;
    // A function could exit or reassign under a cleanup command's name.
    let functions = items
        .iter()
        .any(|(node, _)| node.dfs().any(|n| n.kind() == "function_definition"));
    // `$((rc=0))` and `${rc:=0}` assign while expanding.
    let assigns = |node: &BashNode| {
        node.dfs().any(|n| match n.kind().as_ref() {
            "arithmetic_expansion" => true,
            "expansion" => n.text().contains('='),
            _ => false,
        })
    };
    let cleanup = |node: &BashNode| {
        body(node.clone()).kind() == "command"
            && !claimed(node, scripts)
            && !assigns(node)
            && commands(node).all(|c| CLEANUP.contains(&program(&c).as_str()))
    };
    let inert = |(node, background): &(BashNode, bool)| {
        !background && (cleanup(node) || reports_status(node, name, &cleanup))
    };
    (capture > 0 && !functions && rest[capture + 1..].iter().all(inert)).then_some(capture)
}

/// `[ $rc -eq 0 ] && echo MATCH`, with an optional `|| echo DIFFERENT`: it reads the saved status
/// `name` and otherwise only runs commands that `cleanup` accepts.
fn reports_status(node: &BashNode, name: &str, cleanup: &dyn Fn(&BashNode) -> bool) -> bool {
    if node.kind() != "list" {
        return false;
    }
    let items: Vec<_> = node.children().filter(|n| n.kind() != "comment").collect();
    let [left, _, right] = items.as_slice() else {
        return false;
    };
    (tests_status(left, name) || reports_status(left, name, cleanup)) && cleanup(right)
}

/// Exactly `[ $name OP INTEGER ]`, or the same with `[[` or `test`. Anything freer could assign
/// (`[[ rc=0 -eq 0 ]]` evaluates arithmetic) or be a check of its own.
fn tests_status(node: &BashNode, name: &str) -> bool {
    let text = node.text();
    let words: Vec<&str> = text.split_whitespace().collect();
    let (variable, operator, value) = match words.as_slice() {
        ["[", variable, operator, value, "]"]
        | ["[[", variable, operator, value, "]]"]
        | ["test", variable, operator, value] => (*variable, *operator, *value),
        _ => return false,
    };
    let variable = variable
        .strip_prefix('"')
        .and_then(|inner| inner.strip_suffix('"'))
        .unwrap_or(variable);
    (variable.strip_prefix('$') == Some(name) || variable == format!("${{{name}}}"))
        && matches!(
            operator,
            "-eq" | "-ne" | "-gt" | "-ge" | "-lt" | "-le" | "=" | "==" | "!="
        )
        && value.bytes().all(|b| b.is_ascii_digit())
}

/// `! grep -q X f`, `! git grep X`, `! test -e f`: one search or test whose errors stay visible.
/// A pipeline or substitution could fail upstream and look like absence, so neither qualifies.
fn absence_test(negated: &BashNode) -> bool {
    let hides_errors = |node: &BashNode| {
        node.dfs().any(|n| {
            n.kind() == "file_redirect" && {
                let text = n.text();
                text.starts_with('2') || text.starts_with('&')
            }
        })
    };
    if negated.dfs().any(|n| {
        matches!(
            n.kind().as_ref(),
            "pipeline" | "command_substitution" | "process_substitution"
        )
    }) || hides_errors(negated)
        || negated
            .parent()
            .is_some_and(|parent| parent.kind() == "redirected_statement" && hides_errors(&parent))
    {
        return false;
    }
    let inner: Vec<_> = negated.children().filter(|n| n.is_named()).collect();
    let [inner] = inner.as_slice() else {
        return false;
    };
    let inner = body(inner.clone());
    if inner.kind() == "test_command" {
        return true;
    }
    if inner.kind() != "command" {
        return false;
    }
    let words: Vec<String> = inner
        .field_children("argument")
        .map(|arg| arg.text().into_owned())
        .collect();
    let quiet_errors = words.iter().any(|word| {
        word == "--no-messages"
            || word
                .strip_prefix('-')
                .is_some_and(|flags| !flags.starts_with('-') && flags.contains('s'))
    });
    match program(&inner).as_str() {
        "test" => true,
        "grep" | "egrep" | "fgrep" | "rg" => !quiet_errors,
        "git" => words.first().is_some_and(|word| word == "grep") && !quiet_errors,
        _ => false,
    }
}

/// Whether `node` runs a check: an assertion, a test runner, or a script this command wrote with
/// assertions in it. Saving such a script is not itself a check.
fn claimed(node: &BashNode, scripts: &[String]) -> bool {
    let text = executed_text(node);
    super::asserts_on_mismatch(&text)
        || super::runs_tests(&text)
        || commands(node).any(|command| {
            let name = launched(&command);
            !NON_WORK.contains(&name.as_str())
                && !CLEANUP.contains(&name.as_str())
                && !matches!(name.as_str(), "chmod" | "mkdir" | "touch")
                && scripts.iter().any(|script| {
                    command.text().split_whitespace().any(|word| {
                        word.trim_matches(['"', '\'']).trim_start_matches("./") == script
                    })
                })
        })
}

/// `node`'s source without text that is only saved to a file, or, in any assignment it contains,
/// `[[ … ]]` conditions, which select what is captured rather than assert it.
fn executed_text(node: &BashNode) -> String {
    let start = node.range().start;
    let mut dropped: Vec<_> = node
        .dfs()
        .filter_map(|n| saved_heredoc(&n))
        .map(|(_, body)| body.range())
        .collect();
    for assignment in node.dfs().filter(|n| n.kind() == "variable_assignment") {
        dropped.extend(
            assignment
                .dfs()
                .filter(|n| matches!(n.kind().as_ref(), "if_statement" | "elif_clause"))
                .flat_map(|n| n.field_children("condition").collect::<Vec<_>>())
                .filter(|condition| condition.kind() == "test_command")
                .map(|condition| condition.range()),
        );
    }
    dropped.sort_by_key(|range| range.start);
    let source = node.text();
    let mut text = String::with_capacity(source.len());
    let mut at = 0;
    for range in dropped {
        let (from, to) = (range.start - start, range.end - start);
        if from >= at {
            text.push_str(&source[at..from]);
            text.push_str("true");
            at = to;
        }
    }
    text.push_str(&source[at..]);
    text
}

/// For `cat > FILE <<EOF`, the target and the body. `None` when the body also feeds a command.
fn saved_heredoc<'r>(node: &BashNode<'r>) -> Option<(String, BashNode<'r>)> {
    if node.kind() != "redirected_statement" {
        return None;
    }
    // The redirect belongs to the last command of `mkdir -p d && cat > f <<EOF`.
    let writer = commands(&node.field("body")?).last()?;
    if program(&writer) != "cat" || writer.field("argument").is_some() {
        return None;
    }
    let mut target = None;
    let mut body = None;
    for redirect in node.dfs() {
        match redirect.kind().as_ref() {
            "file_redirect" if redirect.text().starts_with('>') => {
                let file = redirect.field("destination")?.text().into_owned();
                target = Some(
                    file.trim_matches(['"', '\''])
                        .trim_start_matches("./")
                        .to_owned(),
                );
            }
            "heredoc_redirect"
                if redirect
                    .children()
                    .any(|n| matches!(n.kind().as_ref(), "pipeline" | "list" | "command")) =>
            {
                return None;
            }
            "heredoc_body" => body = Some(redirect),
            _ => {}
        }
    }
    Some((target?, body?))
}

fn asserting_scripts(root: &BashNode) -> Vec<String> {
    root.dfs()
        .filter_map(|node| saved_heredoc(&node))
        .filter(|(_, body)| super::asserts_on_mismatch(&body.text()))
        .map(|(target, _)| target)
        .collect()
}

/// A literal server launch is setup, never evidence. Skip only simple foreground
/// preparation. `block` still requires the client's failure to reach the caller.
fn server_setup(node: &BashNode, later: &[(BashNode, bool)], scripts: &[String]) -> bool {
    let Some((check, false)) = later.iter().find(|(step, background)| {
        *background
            || step.kind() != "command"
            || !matches!(program(step).as_str(), "sleep" | "cd" | "rm" | "rmdir")
            || crate::agent::safety::approval::shell_words(&step.text()).is_none()
            || claimed(step, scripts)
    }) else {
        return false;
    };
    if !node.parent().is_some_and(|p| p.kind() == "program")
        || commands(node).count() != 1
        || claimed(node, scripts)
    {
        return false;
    }
    let launch = body(node.clone());
    let text = launch.text();
    let text = text.strip_prefix("setsid ").unwrap_or(&text);
    let text = text.strip_prefix("nohup ").unwrap_or(text);
    let client = body(check.clone());
    launch.kind() == "command"
        && matches!(text, "python server.py" | "python3 server.py" | "./server")
        && client.kind() == "command"
        && commands(check).count() == 1
        && foreground_client(&client)
        && claimed(check, scripts)
}

fn foreground_client(client: &BashNode) -> bool {
    let name = program(client);
    let supported = |name: &str| matches!(name, "python" | "python3" | "pytest" | "curl");
    if name != "timeout" {
        return supported(&name);
    }
    // Only the duration + command form. Options like `--help` never run the client.
    let mut args = client.field_children("argument");
    args.next().is_some_and(|n| n.text().parse::<u64>().is_ok())
        && args.next().is_some_and(|n| supported(&n.text()))
}

impl Shell<'_> {
    /// `in_loop`: the block repeats, so even its last statement's failure is overwritten by the
    /// next iteration.
    fn block(&mut self, items: &[(BashNode, bool)], pos: Pos, in_loop: bool) -> Result<(), Mask> {
        let last = items.iter().rposition(|(s, _)| !transparent(s));
        // A trailing display (`…; echo done`) reports its own zero; the last work statement
        // before it is then the effective check, and its failure must stop the script.
        let display_tail = last.is_some_and(|i| !is_work(&items[i].0) && !is_guard(&items[i].0));
        let effective = if display_tail {
            items.iter().rposition(|(s, bg)| !bg && is_work(s))
        } else {
            None
        };
        for (index, (statement, background)) in items.iter().enumerate() {
            if *background {
                if is_work(statement) && !server_setup(statement, &items[index + 1..], self.scripts)
                {
                    return Err(Mask::Background);
                }
                // A background `set` runs in a subshell; any options it names are now unknown.
                let mut copy = *self;
                copy.walk(statement, pos.conditional())?;
                continue;
            }
            let is_last = Some(index) == last && !in_loop;
            let matters = is_last
                || (claimed(statement, self.scripts)
                    && !selects_value(statement, &items[index + 1..]))
                || Some(index) == effective
                || captured_operand(statement, &items[index + 1..], self.scripts);
            if !matters {
                // Lenient sequencing: still track `set`, but a swallowed setup step is not a
                // swallowed check.
                match self.walk(statement, pos) {
                    Err(Mask::MisplacedSet) => return Err(Mask::MisplacedSet),
                    _ => continue,
                }
            }
            if let Err(mask) = self.walk(statement, pos) {
                // A package listing filtered for display after a checked command is
                // not itself the check. Never excuse a standalone pipe or assertion.
                if mask == Mask::Pipeline
                    && self.errexit
                    && statement.kind() == "pipeline"
                    && !claimed(statement, self.scripts)
                    && items[..index].last().is_some_and(|(prev, bg)| {
                        !bg && body(prev.clone()).kind() == "command" && claimed(prev, self.scripts)
                    })
                    && let [list, grep] = commands(statement).collect::<Vec<_>>().as_slice()
                    && matches!(list.text().as_ref(), "pip list" | "pip3 list")
                    && program(grep) == "grep"
                    && (grep.field_children("argument").count() == 1
                        || (grep.field_children("argument").count() == 2
                            && grep.field("argument").is_some_and(|arg| arg.text() == "-i")))
                {
                    continue;
                }
                return Err(mask);
            }
            if !is_last && !self.protected(statement) {
                return Err(if display_tail {
                    Mask::TrailingDisplay
                } else {
                    Mask::Unchecked
                });
            }
        }
        Ok(())
    }

    /// Whether a failure of `node`, which is not the block's final status, stops the script.
    fn protected(&self, node: &BashNode) -> bool {
        let node = body(node.clone());
        match node.kind().as_ref() {
            "if_statement"
            | "case_statement"
            | "for_statement"
            | "c_style_for_statement"
            | "while_statement"
            | "until_statement"
            | "function_definition" => true,
            "negated_command" => !is_work(&node),
            "list" => {
                let items: Vec<_> = node.children().filter(|n| n.kind() != "comment").collect();
                let [left, operator, right] = items.as_slice() else {
                    return false;
                };
                match operator.kind().as_ref() {
                    "||" => {
                        is_guard(right)
                            || records_failure(right, self.flag)
                            || self.protected(right)
                    }
                    // `test X && exit 1` is a guard; otherwise `set -e` ignores a failure
                    // left of `&&`.
                    "&&" => is_guard(right) || (!is_work(left) && self.protected(right)),
                    _ => false,
                }
            }
            _ => self.errexit || !is_work(&node),
        }
    }

    fn walk(&mut self, node: &BashNode, pos: Pos) -> Result<(), Mask> {
        match node.kind().as_ref() {
            "comment" | "function_definition" => Ok(()),
            "command" => {
                if program(node) == "set" {
                    self.set(node, pos)?;
                }
                self.substitutions(node)
            }
            "redirected_statement" => {
                // `cmd <<'EOF' | tail`: tree-sitter puts the rest of the pipeline inside the
                // heredoc redirect, so `cmd` is an upstream stage.
                let piped: Vec<_> = node
                    .children()
                    .filter(|n| n.kind() == "heredoc_redirect")
                    .flat_map(|redirect| {
                        redirect
                            .children()
                            .filter(|n| {
                                matches!(n.kind().as_ref(), "pipeline" | "list" | "command")
                            })
                            .collect::<Vec<_>>()
                    })
                    .collect();
                if let Some(inner) = node.field("body") {
                    if piped.iter().any(|n| n.kind() == "pipeline")
                        && !self.pipefail
                        && !filter_only(&inner)
                    {
                        return Err(Mask::Pipeline);
                    }
                    self.walk(&inner, pos)?;
                }
                for rest in &piped {
                    let mut subshell = *self;
                    subshell.walk(rest, pos.conditional())?;
                }
                Ok(())
            }
            "pipeline" => {
                let stages: Vec<_> = node
                    .children()
                    .filter(|n| n.is_named() && n.kind() != "comment")
                    .collect();
                // Bash negates the whole pipeline even when the parser attaches `!` to one stage.
                if !pos.condition && stages.iter().any(|s| s.kind() == "negated_command") {
                    return Err(Mask::Negated);
                }
                if let Some((last, upstream)) = stages.split_last() {
                    if !self.pipefail && upstream.iter().any(|stage| !filter_only(stage)) {
                        return Err(Mask::Pipeline);
                    }
                    // `a | b | c || true` can parse with `c || true` as the last stage; the
                    // `||` still applies to the whole pipeline.
                    if last.kind() == "list" && !pos.condition {
                        let items: Vec<_> =
                            last.children().filter(|n| n.kind() != "comment").collect();
                        if let [left, operator, right] = items.as_slice()
                            && operator.kind() == "||"
                            && !is_guard(right)
                            && !is_work(right)
                            && (is_work(left) || upstream.iter().any(is_work))
                        {
                            return Err(Mask::Or);
                        }
                    }
                }
                for stage in &stages {
                    let mut subshell = *self;
                    subshell.walk(stage, pos.conditional())?;
                }
                Ok(())
            }
            "list" => {
                let items: Vec<_> = node.children().filter(|n| n.kind() != "comment").collect();
                let [left, operator, right] = items.as_slice() else {
                    return Err(Mask::Unparsed);
                };
                if operator.kind() == "||" && records_failure(right, self.flag) {
                    return self.walk(left, pos);
                }
                let guard = is_guard(right);
                if operator.kind() == "||"
                    && !guard
                    && !is_work(right)
                    && is_work(left)
                    && !pos.condition
                {
                    return Err(Mask::Or);
                }
                // `test X && exit 1`: the left side only decides whether to fail.
                let guarded_if = operator.kind() == "&&" && guard;
                // Bash disables errexit throughout a group tested by `||`.
                // A failure diagnostic only sees the group's final status.
                if operator.kind() == "||" && guard {
                    if commands(left).any(|cmd| program(&cmd) == "set") {
                        return Err(Mask::MisplacedSet);
                    }
                    let mut tested = *self;
                    tested.errexit = false;
                    tested.walk(left, pos)?;
                } else {
                    self.walk(left, if guarded_if { pos.condition() } else { pos })?;
                }
                if operator.kind() == "||" && right.kind() == "compound_statement" {
                    if guard {
                        return Ok(());
                    }
                    // A diagnostic diff makes the group look like work even when it
                    // can exit successfully before or after reporting the mismatch.
                    if commands(right).any(|c| program(&c) == "exit") {
                        return Err(Mask::Or);
                    }
                }
                self.walk(right, pos.conditional())
            }
            "negated_command" => {
                if !pos.condition && is_work(node) && !absence_test(node) {
                    return Err(Mask::Negated);
                }
                for inner in node.children().filter(|n| n.is_named()) {
                    self.walk(&inner, pos.condition())?;
                }
                Ok(())
            }
            "subshell" => {
                let mut subshell = *self;
                subshell.block(&statements(node), pos, false)
            }
            "compound_statement" => self.block(&statements(node), pos, false),
            "if_statement" | "elif_clause" | "else_clause" => {
                let conditions: Vec<usize> = node
                    .field_children("condition")
                    .map(|n| n.node_id())
                    .collect();
                let mut body = Vec::new();
                for (child, background) in statements(node) {
                    if conditions.contains(&child.node_id()) {
                        self.walk(&child, pos.condition().conditional())?;
                    } else if matches!(child.kind().as_ref(), "elif_clause" | "else_clause") {
                        self.walk(&child, pos)?;
                    } else {
                        body.push((child, background));
                    }
                }
                self.block(&body, pos.conditional(), false)
            }
            "while_statement" | "until_statement" | "for_statement" | "c_style_for_statement" => {
                for condition in node.field_children("condition") {
                    self.walk(&condition, pos.condition().conditional())?;
                }
                match node.field("body") {
                    Some(group) => self.block(&statements(&group), pos.conditional(), true),
                    None => Ok(()),
                }
            }
            "case_statement" => {
                for item in node.children().filter(|n| n.kind() == "case_item") {
                    let values: Vec<usize> =
                        item.field_children("value").map(|n| n.node_id()).collect();
                    let body: Vec<_> = statements(&item)
                        .into_iter()
                        .filter(|(n, _)| !values.contains(&n.node_id()))
                        .collect();
                    self.block(&body, pos.conditional(), false)?;
                }
                Ok(())
            }
            _ => self.substitutions(node),
        }
    }

    /// Command substitutions run in subshells (without `set -e`, which bash does not inherit).
    fn substitutions(&self, node: &BashNode) -> Result<(), Mask> {
        for substitution in node.dfs().filter(|n| n.kind() == "command_substitution") {
            // Only the outermost substitutions; nested ones are walked from there.
            if substitution
                .ancestors()
                .take_while(|a| a.node_id() != node.node_id())
                .any(|a| a.kind() == "command_substitution")
            {
                continue;
            }
            let mut subshell = Shell {
                errexit: false,
                ..*self
            };
            subshell.block(
                &statements(&substitution),
                Pos::default().condition(),
                false,
            )?;
        }
        Ok(())
    }

    /// Apply `set -e`, `set -o pipefail`, `set +e`, … in place.
    fn set(&mut self, node: &BashNode, pos: Pos) -> Result<(), Mask> {
        let words: Vec<String> = node
            .field_children("argument")
            .map(|arg| arg.text().into_owned())
            .collect();
        let mut next = *self;
        let mut words = words.iter();
        while let Some(word) = words.next() {
            if word == "--" || word == "-" {
                break;
            }
            let on = match word.as_bytes().first() {
                Some(b'-') => true,
                Some(b'+') => false,
                _ => break,
            };
            for flag in word[1..].chars() {
                match flag {
                    'e' => next.errexit = on,
                    'o' => match words.next().map(String::as_str) {
                        Some("pipefail") => next.pipefail = on,
                        Some("errexit") => next.errexit = on,
                        _ => {}
                    },
                    _ => {}
                }
            }
        }
        let changed = next.errexit != self.errexit || next.pipefail != self.pipefail;
        if changed && pos.conditional {
            return Err(Mask::MisplacedSet);
        }
        *self = next;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
