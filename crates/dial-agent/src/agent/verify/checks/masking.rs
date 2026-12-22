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
//! * `!` turns a crashing command into a success outside `if`/`while` conditions;
//! * `if`/`while` conditions are control flow, not swallowed failures;
//! * a trailing display (`…; echo done`) reports its own zero unless earlier work exits on
//!   failure (`set -e` or a guard);
//! * a check statement before the last one counts only when its failure stops the script.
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
    /// `! check` outside a condition.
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

pub(in crate::agent) fn masking(command: &str) -> Option<Mask> {
    let ast = SupportLang::Bash.ast_grep(command);
    let root = ast.root();
    if root.get_inner_node().has_error() {
        // A pipe we cannot place could be hiding a failure; otherwise the exit status stands.
        return command.contains('|').then_some(Mask::Unparsed);
    }
    let mut shell = Shell::default();
    shell.block(&statements(&root), Pos::default(), false).err()
}

#[derive(Clone, Copy, Default)]
struct Shell {
    errexit: bool,
    pipefail: bool,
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

fn commands<'r>(node: &BashNode<'r>) -> impl Iterator<Item = BashNode<'r>> {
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
        || commands(node).any(|c| !NON_WORK.contains(&program(&c).as_str()))
}

/// Whether every program in an upstream pipeline stage only reads or filters text.
fn filter_only(node: &BashNode) -> bool {
    !node.dfs().any(|n| n.kind() == "test_command")
        && commands(node).all(|c| {
            let name = program(&c);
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
            "echo" | "printf" | "cat" | "diff" | "cmp"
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
fn captured_operand(statement: &BashNode, later: &[(BashNode, bool)]) -> bool {
    statement.kind() == "variable_assignment"
        && statement
            .dfs()
            .any(|n| n.kind() == "pipeline" && !filter_only(&n))
        && statement.field("name").is_some_and(|name| {
            later.iter().any(|(check, _)| {
                claimed(check)
                    && check
                        .dfs()
                        .any(|n| n.kind() == "variable_name" && n.text() == name.text())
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

fn claimed(node: &BashNode) -> bool {
    let text = node.text();
    super::asserts_on_mismatch(&text) || super::runs_tests(&text)
}

impl Shell {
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
                if is_work(statement) {
                    return Err(Mask::Background);
                }
                // A background `set` runs in a subshell; any options it names are now unknown.
                let mut copy = *self;
                copy.walk(statement, pos.conditional())?;
                continue;
            }
            let is_last = Some(index) == last && !in_loop;
            let matters = is_last
                || claimed(statement)
                || Some(index) == effective
                || captured_operand(statement, &items[index + 1..]);
            if !matters {
                // Lenient sequencing: still track `set`, but a swallowed setup step is not a
                // swallowed check.
                match self.walk(statement, pos) {
                    Err(Mask::MisplacedSet) => return Err(Mask::MisplacedSet),
                    _ => continue,
                }
            }
            self.walk(statement, pos)?;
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
                    "||" => is_guard(right) || self.protected(right),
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
                self.walk(left, if guarded_if { pos.condition() } else { pos })?;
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
                if !pos.condition && is_work(node) {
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
