//! Source parsing. Diagnostics are advisory, except that small/lean local tiers refuse edits that
//! add parser errors to a high-confidence grammar (see [`refusal`]). Never a type or behavior check.
use ast_grep_core::{AstGrep, Language};
use ast_grep_language::SupportLang;
use serde_json::{Value, json};
use std::path::Path;

mod delimiter;

/// ast-grep maps `.zsh` (and zsh rc names) to the Bash grammar, which reports false parse errors on
/// zsh-only syntax. No zsh grammar is linked, so zsh is reported unsupported and never blocks anything.
fn language(path: &Path) -> Option<SupportLang> {
    if is_zsh(path) {
        return None;
    }
    SupportLang::from_path(path)
}
fn is_zsh(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()) == Some("zsh")
        || matches!(
            path.file_name().and_then(|n| n.to_str()),
            Some(".zshrc" | "zshrc" | ".zprofile" | ".zlogin")
        )
}
type Tree = AstGrep<ast_grep_core::tree_sitter::StrDoc<SupportLang>>;
type Position = (usize, usize, bool);

struct Parsed {
    lang: SupportLang,
    tree: Tree,
    errors: Vec<Position>,
}

impl Parsed {
    fn parse(path: &Path, content: &str) -> Result<Self, &'static str> {
        if content.len() > 4 * 1024 * 1024 {
            return Err("source exceeds parser budget");
        }
        let lang = language(path).ok_or("no syntax parser for this extension")?;
        #[cfg(test)]
        tests::PARSES.set(tests::PARSES.get() + 1);
        let tree = AstGrep::try_new(content, lang).map_err(|_| "parser unavailable")?;
        let errors = error_positions(lang, &tree);
        Ok(Self { lang, tree, errors })
    }

    fn report(&self) -> Value {
        let errors: Vec<_> = self
            .errors
            .iter()
            .take(33)
            .map(|(line, column, missing)| json!({"line":line,"column":column,"missing":missing}))
            .collect();
        json!({"supported":true,"language":self.lang.to_string(),"errors":errors,"valid":errors.is_empty()})
    }

    fn would_refuse(&self, prior: &Self) -> bool {
        high_confidence(self.lang) && self.errors.len() > prior.errors.len()
    }
}

pub fn report(path: &Path, content: &str) -> Value {
    Parsed::parse(path, content).map_or_else(
        |reason| json!({"supported":false,"reason":reason}),
        |p| p.report(),
    )
}

/// Declaration kinds whose header (everything before the body) is a call or construction contract.
const SIGNATURE_KINDS: &[&str] = &[
    "function_item",
    "function_signature_item",
    "function_definition",
    "function_declaration",
    "method_declaration",
    "method_definition",
    "struct_item",
    "enum_item",
    "trait_item",
    "class_definition",
    "class_declaration",
    "interface_declaration",
];

/// Exact declaration-name locations for a small set of navigation hints. A name in a
/// comment, call expression or signature's argument is not the declared symbol.
pub(crate) fn declaration_sites(
    path: &Path,
    content: &str,
    names: &[&str],
) -> Vec<(String, usize)> {
    let Some(tree) = language(path).and_then(|lang| AstGrep::try_new(content, lang).ok()) else {
        return Vec::new();
    };
    tree.root()
        .dfs()
        .filter_map(|node| {
            if !SIGNATURE_KINDS.contains(&node.kind().as_ref()) {
                return None;
            }
            let name = node.field("name")?;
            let text = name.text();
            names
                .contains(&text.as_ref())
                .then(|| (text.into_owned(), name.start_pos().line() + 1))
        })
        .take(3)
        .collect()
}

/// Named declarations in `content` with their whitespace-normalized header text (the source
/// before the body), used to detect signature changes between two versions of a file. `None`
/// when no parser applies or the source exceeds the parser budget.
pub fn signatures(path: &Path, content: &str) -> Option<Vec<(String, String)>> {
    if content.len() > 4 * 1024 * 1024 {
        return None;
    }
    let lang = language(path)?;
    let tree = AstGrep::try_new(content, lang).ok()?;
    Some(headers(&tree, content, 0..content.len()))
}

fn headers(tree: &Tree, content: &str, span: std::ops::Range<usize>) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for node in tree.root().dfs() {
        if !SIGNATURE_KINDS.contains(&node.kind().as_ref()) {
            continue;
        }
        let Some(name) = node.field("name") else {
            continue;
        };
        let start = node.range().start;
        let end = node
            .field("body")
            .map_or(node.range().end, |body| body.range().start);
        if start >= span.end || end <= span.start {
            continue;
        }
        let header = content
            .get(start..end)
            .unwrap_or_default()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        out.push((name.text().into_owned(), header));
        if out.len() == 4000 {
            break;
        }
    }
    out
}

// Reuse the proposal's syntax tree. Pay for a prior parse only when the changed span
// overlaps a recognized header, and only for small files. Body-only edits stay quiet.
fn changed_header(path: &Path, before: &str, after: &str, parsed: &Parsed) -> Option<String> {
    if before.is_empty() || before.len().max(after.len()) > 32 * 1024 {
        return None;
    }
    let prefix = before
        .bytes()
        .zip(after.bytes())
        .take_while(|(a, b)| a == b)
        .count();
    let suffix = before.as_bytes()[prefix..]
        .iter()
        .rev()
        .zip(after.as_bytes()[prefix..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let candidates = headers(&parsed.tree, after, prefix..after.len() - suffix);
    if candidates.is_empty() {
        return None;
    }
    let prior = Parsed::parse(path, before).ok()?;
    if !prior.errors.is_empty() {
        return None;
    }
    let old = headers(&prior.tree, before, 0..before.len());
    candidates.into_iter().find_map(|(name, header)| {
        let mut matches = old.iter().filter(|(old_name, _)| old_name == &name);
        let (_, previous) = matches.next()?;
        (matches.next().is_none() && previous != &header && name.len() <= 48)
            .then(|| format!("Declaration header changed: {name} (callers not checked)"))
    })
}
pub fn advisory(path: &Path, before: &str, proposed: &str) -> Option<String> {
    let after = Parsed::parse(path, proposed).ok()?;
    if after.errors.is_empty() {
        return None;
    }
    advisory_from(path, Parsed::parse(path, before).ok().as_ref(), &after)
}

fn advisory_from(path: &Path, prior: Option<&Parsed>, after: &Parsed) -> Option<String> {
    let &(line, column, missing) = after.errors.first()?;
    let new = after.errors.len().min(33);
    let old = prior.map_or(0, |p| p.errors.len().min(33));
    Some(format!(
        "Syntax advisory for {}: {} parser errors (previously {}). First error: {}. The change was not blocked; the parser may not support this dialect. Use the language's own checks. This is not a type or behavioral check.",
        path.display(),
        new,
        old,
        json!({"line":line,"column":column,"missing":missing})
    ))
}
/// Grammars whose tree-sitter parsers are trusted enough to refuse an edit that adds errors.
fn high_confidence(lang: SupportLang) -> bool {
    matches!(
        lang,
        SupportLang::Rust
            | SupportLang::Python
            | SupportLang::TypeScript
            | SupportLang::Tsx
            | SupportLang::JavaScript
            | SupportLang::Go
    )
}
/// Error/missing node positions (1-based line, column, missing), bounded so huge broken files stay cheap.
fn error_positions(lang: SupportLang, tree: &Tree) -> Vec<Position> {
    tree.root()
        .dfs()
        .filter(|node| {
            node.is_error()
                || node.is_missing()
                || (lang == SupportLang::Python
                    && node.kind() == "string_content"
                    && node.parent().is_some_and(|parent| {
                        parent.kind() == "string"
                            && python_short_string_newline(&node.text(), &parent.text())
                    }))
        })
        .take(4096)
        .map(|node| {
            let pos = node.start_pos();
            (pos.line() + 1, pos.column(&node) + 1, node.is_missing())
        })
        .collect()
}

/// The Python tree-sitter grammar accepts unescaped newlines in short string content.
/// Check only string-content nodes: triple quotes and multiline f-string expressions are valid.
fn python_short_string_newline(content: &str, string: &str) -> bool {
    let Some(quote) = string.find(['\'', '"']) else {
        return false;
    };
    if string[quote..].starts_with("\"\"\"") || string[quote..].starts_with("'''") {
        return false;
    }
    let mut escaped = false;
    let mut bytes = content.bytes().peekable();
    while let Some(byte) = bytes.next() {
        match byte {
            b'\\' => escaped = !escaped,
            b'\r' | b'\n' => {
                if !escaped {
                    return true;
                }
                if byte == b'\r' && bytes.peek() == Some(&b'\n') {
                    bytes.next();
                }
                escaped = false;
            }
            _ => escaped = false,
        }
    }
    false
}
/// The refusal for an edit that raises the parser error count of a high-confidence grammar, naming
/// the first new error with a few lines of the would-be result. `None` lets the edit proceed.
pub(crate) fn refusal(path: &Path, rel: &str, before: &str, after: &str) -> Option<String> {
    if before.len() > 4 * 1024 * 1024 || !language(path).is_some_and(high_confidence) {
        return None;
    }
    let new = Parsed::parse(path, after).ok()?;
    if new.errors.is_empty() {
        return None;
    }
    let old = Parsed::parse(path, before).ok()?;
    new.would_refuse(&old)
        .then(|| refusal_message(rel, before, after, &old, &new))
}

fn refusal_message(
    rel: &str,
    before: &str,
    after: &str,
    prior: &Parsed,
    proposed: &Parsed,
) -> String {
    let lang = proposed.lang;
    let (old, new) = (&prior.errors, &proposed.errors);
    let old_lines: Vec<&str> = before.lines().collect();
    let new_lines: Vec<&str> = after.lines().collect();
    let prefix = old_lines
        .iter()
        .zip(&new_lines)
        .take_while(|(a, b)| a == b)
        .count();
    let suffix = old_lines[prefix..]
        .iter()
        .rev()
        .zip(new_lines[prefix..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let changed = prefix + 1..=new_lines.len().saturating_sub(suffix).max(prefix + 1);
    let &(line, column, missing) = new
        .iter()
        .find(|(line, ..)| changed.contains(line))
        .or_else(|| new.iter().find(|error| !old.contains(error)))
        .unwrap_or(&new[0]);
    let last = new_lines.len().max(1);
    let window = (line.saturating_sub(2).max(1)..=(line + 2).min(last))
        .map(|n| format!("{n}:{}", new_lines.get(n - 1).copied().unwrap_or("")))
        .collect::<Vec<_>>()
        .join("\n");
    let changed_old = old_lines.len().saturating_sub(prefix + suffix);
    let changed_new = &new_lines[prefix..new_lines.len().saturating_sub(suffix).max(prefix)];
    format!(
        "Edit refused: it would add {lang} syntax errors to {rel} ({} before, {} after); nothing was written. First new error at {line}:{column} ({}). Would-be result:\n{window}\n{} {} Earlier reads and tags stay valid. If the code is valid, retry with allow_syntax_errors: true.",
        old.len(),
        new.len(),
        if missing {
            "missing token"
        } else {
            "unexpected text"
        },
        not_landed(before, changed_new),
        refusal_advice(old_lines.len(), changed_old, changed_new.len()),
    )
}

/// Lines an edit may change before a refusal suggests splitting it.
const LARGE_EDIT_LINES: usize = 40;

/// State that the refused edit added nothing, naming identifiers it would have introduced so a
/// later call does not rely on them.
fn not_landed(before: &str, changed: &[&str]) -> String {
    let words = |text: &str| -> Vec<String> {
        text.split(|c: char| !(c.is_alphanumeric() || c == '_'))
            .filter(|word| {
                word.len() >= 3 && word.starts_with(|c: char| c.is_alphabetic() || c == '_')
            })
            .map(str::to_owned)
            .collect()
    };
    let existing: std::collections::HashSet<String> = words(before).into_iter().collect();
    let mut new_names = Vec::new();
    for word in changed.iter().flat_map(|line| words(line)) {
        if !existing.contains(&word) && !new_names.contains(&word) {
            new_names.push(word);
        }
    }
    let names = match new_names.len() {
        0 => String::new(),
        n => format!(
            ", including the new name{} {}{}",
            if n == 1 { "" } else { "s" },
            new_names
                .iter()
                .take(6)
                .map(|name| format!("`{name}`"))
                .collect::<Vec<_>>()
                .join(", "),
            if n > 6 { " and others" } else { "" }
        ),
    };
    format!(
        "Nothing from this edit exists in the file{names}; code that uses it will fail until an edit containing it is applied."
    )
}

/// Retry advice scaled to the refused change: a whole-file rewrite belongs in `write`, and a large
/// edit is easier to get right in smaller pieces.
fn refusal_advice(file_lines: usize, changed_old: usize, changed_new: usize) -> String {
    if file_lines >= LARGE_EDIT_LINES && changed_old * 5 >= file_lines * 4 {
        "This edit replaces most of the file: send the complete new content once with `write` instead of repeating the old text in an edit, or make smaller edits.".to_owned()
    } else if changed_old.max(changed_new) >= LARGE_EDIT_LINES {
        format!(
            "This edit changes {} lines: split it into smaller edits (one function or block each) and check each result before the next.",
            changed_old.max(changed_new)
        )
    } else {
        "Fix the edit text and retry.".to_owned()
    }
}
/// Grammar for block and context resolution: the extension's language, or bash for shell rc files
/// whose names carry none. zsh has no linked grammar and is never guessed.
fn source_language(path: &Path) -> Option<SupportLang> {
    if is_zsh(path) {
        return None;
    }
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("");
    SupportLang::from_path(path).or_else(|| {
        matches!(
            name,
            ".bashrc"
                | ".zshrc"
                | ".bash_profile"
                | ".bash_logout"
                | ".zprofile"
                | ".zlogin"
                | ".profile"
                | "bashrc"
                | "zshrc"
        )
        .then(|| SupportLang::from_path(Path::new("source.sh")))
        .flatten()
    })
}

/// Statement-sequence containers: they begin at their first child rather than at a header row, so
/// they never identify a construct.
fn is_container_kind(kind: &str) -> bool {
    matches!(
        kind,
        "statement_list"
            | "block"
            | "body_statement"
            | "statements"
            | "body"
            | "indented_block"
            | "block_mapping"
            | "block_sequence"
            | "import_list"
            | "hash_literal_body"
    )
}

/// One enclosing construct: its grammar node kind and the trimmed text of the row it opens on.
pub(crate) use dial_hashline::recovery::Enclosing;

/// For each requested 1-based line, the constructs enclosing it, innermost first. Identity is the
/// node kind plus its opening row's text rather than any position, so an identical block elsewhere
/// in the file is told apart while unrelated edits above or below do not matter. Only multi-line
/// constructs that begin above the line itself count; containers and parser-recovery nodes are
/// skipped. `None` when no grammar is linked for `path` or the source is too large.
pub(crate) fn enclosing_constructs(
    path: &Path,
    source: &str,
    requested: &[usize],
) -> Option<std::collections::BTreeMap<usize, Vec<Enclosing>>> {
    if source.len() > 4 * 1024 * 1024 {
        return None;
    }
    let lang = source_language(path)?;
    let tree = AstGrep::try_new(source, lang).ok()?;
    let root = tree.root().get_inner_node();
    let rows: Vec<&str> = source.split('\n').collect();
    let mut starts = Vec::with_capacity(rows.len());
    let mut offset = 0;
    for row in &rows {
        starts.push(offset);
        offset += row.len() + 1;
    }
    let mut output = std::collections::BTreeMap::new();
    for &line in requested {
        let Some(row) = line.checked_sub(1).filter(|row| *row < rows.len()) else {
            continue;
        };
        let column = rows[row]
            .bytes()
            .position(|byte| byte != b' ' && byte != b'\t' && byte != b'\r')
            .unwrap_or(0);
        let at = starts[row] + column;
        let mut chain = Vec::new();
        let mut node = root.named_descendant_for_byte_range(at, at + 1);
        while let Some(current) = node {
            let (start, end) = (current.start_position(), current.end_position());
            if current.id() != root.id()
                && !current.is_error()
                && !is_container_kind(current.kind())
                && start.row != row
                && end.row > start.row
                && let Some(opener) = rows.get(start.row)
            {
                chain.push((current.kind().to_owned(), opener.trim().to_owned()));
            }
            node = current.parent();
        }
        output.insert(line, chain);
    }
    Some(output)
}

/// Block resolution, adapted to Dial's already-linked tree-sitter grammars.
/// Parse once for all requested anchors; never swallow a statement-sequence container or
/// an error-recovery subtree. Unsupported grammars return None to the explicit fallback.
pub(crate) fn block_ends(
    path: &Path,
    source: &str,
    requested: &[usize],
) -> Option<std::collections::BTreeMap<usize, Result<usize, String>>> {
    let lang = source_language(path)?;
    let tree = AstGrep::try_new(source, lang).ok()?;
    let root = tree.root().get_inner_node();
    let wanted: std::collections::BTreeSet<_> = requested.iter().copied().collect();
    let mut output = std::collections::BTreeMap::new();
    let mut offset = 0;
    for (row, text) in source.split_inclusive('\n').enumerate() {
        let line = row + 1;
        if wanted.contains(&line) {
            let resolved = (|| {
                let column = text
                    .bytes()
                    .position(|byte| {
                        byte != b' ' && byte != b'\t' && byte != b'\r' && byte != b'\n'
                    })
                    .ok_or_else(|| format!("line {line} is blank; anchor a construct opener"))?;
                let mut node = root
                    .named_descendant_for_byte_range(offset + column, offset + column + 1)
                    .ok_or_else(|| format!("line {line} has no syntax block"))?;
                if node.id() == root.id() {
                    return Err(format!(
                        "line {line} does not open a syntax block; use an explicit range"
                    ));
                }
                if node.start_position().row != row {
                    return Err(format!(
                        "line {line} is a continuation or closing delimiter, not a block opener"
                    ));
                }
                while let Some(parent) = node.parent() {
                    if parent.id() == root.id() || parent.start_position().row != row {
                        break;
                    }
                    if is_container_kind(parent.kind()) && parent.start_byte() == node.start_byte()
                    {
                        let mut next = node.next_named_sibling();
                        let mut skipped = false;
                        while next.is_some_and(|node| node.is_extra()) {
                            skipped = true;
                            next = next.unwrap().next_named_sibling();
                        }
                        if next.is_some_and(|next| {
                            next.start_position().row > node.end_position().row
                                && next.start_position().column == node.start_position().column
                        }) || next.is_none() && skipped
                        {
                            break;
                        }
                    }
                    node = parent;
                }
                if node.has_error() {
                    return Err(format!(
                        "line {line} starts a block with syntax errors; use an explicit range"
                    ));
                }
                let end = node.end_position();
                let last = end.row + usize::from(end.column > 0);
                if last <= line {
                    return Err(format!(
                        "line {line} is a single-line construct; use the explicit range form `{line}.={line}` instead of `{line}*`"
                    ));
                }
                Ok(last)
            })();
            output.insert(line, resolved);
        }
        offset += text.len();
    }
    for line in wanted {
        output
            .entry(line)
            .or_insert_with(|| Err(format!("line {line} is outside the file")));
    }
    Some(output)
}

pub(crate) type RepairCallback<'a> =
    &'a dyn Fn(&crate::tools::EditRepairRequest) -> Result<String, String>;
/// A single-use coach slot shared by every file in a transaction. Native editor
/// callbacks carry the owner authorization check and take precedence over the workspace.
pub(crate) struct Coach<'a> {
    callback: Option<RepairCallback<'a>>,
    attempted: bool,
}

impl<'a> Coach<'a> {
    pub(crate) fn new(callback: Option<RepairCallback<'a>>) -> Self {
        Self {
            callback,
            attempted: false,
        }
    }

    fn request(
        &mut self,
        ws: &crate::tools::Workspace,
        request: &crate::tools::EditRepairRequest,
    ) -> Option<String> {
        if std::mem::replace(&mut self.attempted, true) {
            return None;
        }
        match self.callback {
            Some(callback) => callback(request).ok(),
            None => ws.edit_repair.0.as_ref()?.repair(request).ok(),
        }
    }
}

pub(crate) struct PreparedSource {
    pub text: String,
    pub warnings: Vec<String>,
    pub blackbox: Option<Value>,
}
/// An explicit bypass keeps diagnostics but never rewrites the submitted bytes.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum SyntaxGate {
    #[default]
    AdvisoryOnly,
    LocalRepair,
    Block,
}

impl SyntaxGate {
    pub(crate) fn blocks(self) -> bool {
        self == Self::Block
    }
}

/// Validate local and explicitly enabled coach repairs before anything is committed.
/// On abstention the original syntax refusal/advisory policy remains authoritative.
pub(crate) fn prepare_edit(
    ws: &crate::tools::Workspace,
    path: &Path,
    before: &str,
    proposed: &str,
    proposed_seen: Option<&[bool]>,
    coach: &mut Coach<'_>,
    gate: SyntaxGate,
) -> Result<PreparedSource, String> {
    let settings = &ws.edit_settings;
    if settings.blackbox.enabled && ws.edit_blackbox_dir.is_none() {
        return Err("edit.blackbox.enabled requires a private session recording directory".into());
    }
    let mut output = PreparedSource {
        text: proposed.to_owned(),
        warnings: Vec::new(),
        blackbox: None,
    };
    if !settings.blackbox.enabled && !ws.syntax_guard_enabled() && !gate.blocks() {
        return Ok(output);
    }
    // Most proposals are valid. Neither the prior tree nor any repair work is needed then.
    let Ok(parsed) = Parsed::parse(path, proposed) else {
        return Ok(output);
    };
    if parsed.errors.is_empty() {
        if let Some(header) = changed_header(path, before, proposed, &parsed) {
            output.warnings.push(header);
        }
        return Ok(output);
    }
    let prior = Parsed::parse(path, before).ok();
    let regression = prior.as_ref().is_some_and(|p| p.errors.is_empty());
    if regression && settings.blackbox.enabled {
        output.blackbox = Some(
            json!({"path":ws.rel(path),"before":before,"after":proposed,"diagnostics":parsed.report()}),
        );
    }
    let Some(prior) = prior
        .as_ref()
        .filter(|p| gate != SyntaxGate::AdvisoryOnly && parsed.would_refuse(p))
    else {
        output
            .warnings
            .extend(advisory_from(path, prior.as_ref(), &parsed));
        return Ok(output);
    };
    // Expanding local repair must not expand access to the model callback.
    let allow_coach = gate.blocks() && settings.auto_repair.coach;
    if regression
        && settings.auto_repair.enabled
        && (allow_coach || before.len().max(proposed.len()) <= delimiter::MAX_SOURCE_BYTES)
    {
        let after = parsed.report();
        let allowed = settings.enforce_seen_lines.then(|| {
            proposed_seen.map_or_else(
                || {
                    let old = super::hashline::normalize_body(before);
                    let prior = ws.store().witness_flags(path, &old);
                    super::hashline::transition_flags(
                        &old,
                        &super::hashline::normalize_body(proposed),
                        &prior,
                    )
                },
                <[bool]>::to_vec,
            )
        });
        let valid = |fixed: &str| {
            fixed.len() <= super::edit_transaction::MAX_FILE
                && bounded_repair(proposed, fixed, &after)
                && allowed
                    .as_ref()
                    .is_none_or(|flags| repair_seen(proposed, fixed, flags))
        };
        let mut repaired = |fixed: String, route: &str| {
            let line = 1 + proposed
                .lines()
                .zip(fixed.lines())
                .take_while(|(a, b)| a == b)
                .count();
            output.warnings.push(format!("Auto-repair ({route}) restored punctuation at {}:{line}; reparsed, not type-checked or tested", ws.rel(path)));
            output.text = fixed;
        };
        if let Some(fixed) =
            delimiter::restore(path, before, proposed, prior).filter(|fixed| valid(fixed))
        {
            repaired(fixed, "local");
            return Ok(output);
        }
        if allow_coach {
            let mut diagnostics = after.clone();
            if let Some(flags) = &allowed {
                diagnostics["repair_allowed_lines"] =
                    json!(super::hashline::ranges_from_flags(flags));
            }
            let request = crate::tools::EditRepairRequest {
                path: ws.rel(path),
                before: before.to_owned(),
                proposed: proposed.to_owned(),
                diagnostics,
            };
            if let Some(fixed) = coach.request(ws, &request)
                && valid(&fixed)
                && Parsed::parse(path, &fixed).is_ok_and(|p| {
                    p.errors.is_empty()
                        && delimiter::coach_insertions(
                            path,
                            proposed,
                            &parsed.tree,
                            &fixed,
                            &p.tree,
                        )
                })
            {
                repaired(fixed, "coach");
                return Ok(output);
            }
        }
    }
    if !gate.blocks() {
        output
            .warnings
            .extend(advisory_from(path, Some(prior), &parsed));
        return Ok(output);
    }
    Err(refusal_message(
        &ws.rel(path),
        before,
        proposed,
        prior,
        &parsed,
    ))
}
fn bounded_repair(proposed: &str, fixed: &str, diagnostics: &Value) -> bool {
    let old: Vec<_> = proposed.lines().collect();
    let new: Vec<_> = fixed.lines().collect();
    let prefix = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let suffix = old[prefix..]
        .iter()
        .rev()
        .zip(new[prefix..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let end = old.len().saturating_sub(suffix).max(prefix + 1);
    if end.saturating_sub(prefix) > 64 || new.len().saturating_sub(prefix + suffix) > 64 {
        return false;
    }
    let errors: Vec<usize> = diagnostics["errors"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| e["line"].as_u64().map(|n| n as usize))
        .collect();
    (prefix + 1..=end).all(|line| errors.iter().any(|error| line.abs_diff(*error) <= 8))
}
fn repair_seen(proposed: &str, fixed: &str, flags: &[bool]) -> bool {
    let old: Vec<_> = proposed.lines().collect();
    let new: Vec<_> = fixed.lines().collect();
    let prefix = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let suffix = old[prefix..]
        .iter()
        .rev()
        .zip(new[prefix..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let end = old.len().saturating_sub(suffix);
    if prefix == end {
        return old.is_empty()
            || (prefix == 0 || flags.get(prefix - 1) == Some(&true))
                && (prefix == old.len() || flags.get(prefix) == Some(&true));
    }
    (prefix..end).all(|line| flags.get(line) == Some(&true))
}
/// Opt-in full-source records: bounded count/bytes, private modes, no redaction or secrecy claim.
/// Called only after owner authorization and workspace commit.
#[cfg(unix)]
pub(crate) fn record_blackbox(ws: &crate::tools::Workspace, record: &Value) -> Result<(), String> {
    use std::{
        fs::{self, OpenOptions},
        io::Write,
        os::unix::fs::{OpenOptionsExt, PermissionsExt},
        sync::atomic::{AtomicU64, Ordering},
    };
    static RECORD: AtomicU64 = AtomicU64::new(0);
    let dir = ws
        .edit_blackbox_dir
        .as_ref()
        .ok_or("missing edit blackbox directory")?;
    fs::create_dir_all(dir).map_err(|e| format!("creating edit blackbox: {e}"))?;
    let meta = fs::symlink_metadata(dir).map_err(|e| e.to_string())?;
    if !meta.is_dir() || meta.file_type().is_symlink() {
        return Err("edit blackbox must be a real private directory".into());
    }
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).map_err(|e| e.to_string())?;
    use std::os::fd::AsRawFd;
    let lock = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(dir)
        .map_err(|e| e.to_string())?;
    // SAFETY: lock owns the open directory descriptor throughout flock; LOCK_EX has no
    // pointer argument and the descriptor stays alive until the records are published.
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX) } < 0 {
        return Err(format!(
            "locking private edit records: {}",
            std::io::Error::last_os_error()
        ));
    }
    let bytes = serde_json::to_vec(record).map_err(|e| e.to_string())?;
    if bytes.len() > 8 * 1024 * 1024 {
        return Err("parse-regression record exceeds 8 MiB; not recorded".into());
    }
    prune_records(dir, bytes.len())?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_nanos();
    let path = dir.join(format!(
        "edit-regression-{stamp}-{}-{}.json",
        std::process::id(),
        RECORD.fetch_add(1, Ordering::Relaxed)
    ));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
        .map_err(|e| e.to_string())?;
    file.write_all(&bytes)
        .and_then(|_| crate::platform::fs::sync_file(&file))
        .map_err(|e| e.to_string())
}
#[cfg(windows)]
pub(crate) fn record_blackbox(ws: &crate::tools::Workspace, record: &Value) -> Result<(), String> {
    use std::{
        io::Write,
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
    };
    static RECORD: AtomicU64 = AtomicU64::new(0);
    let dir = ws
        .edit_blackbox_dir
        .as_ref()
        .ok_or("missing edit blackbox directory")?;
    std::fs::create_dir_all(dir).map_err(|e| format!("creating edit blackbox: {e}"))?;
    let root = crate::platform::fs::open_dir_nofollow_write(dir).map_err(|e| e.to_string())?;
    crate::platform::fs::set_owner_only_file(&root).map_err(|e| e.to_string())?;
    if !crate::platform::fs::is_owner_only(&root).map_err(|e| e.to_string())? {
        return Err("edit blackbox must be a private directory".into());
    }
    let bytes = serde_json::to_vec(record).map_err(|e| e.to_string())?;
    if bytes.len() > 8 * 1024 * 1024 {
        return Err("parse-regression record exceeds 8 MiB; not recorded".into());
    }
    prune_records(dir, bytes.len())?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_nanos();
    let name = PathBuf::from(format!(
        "edit-regression-{stamp}-{}-{}.json",
        std::process::id(),
        RECORD.fetch_add(1, Ordering::Relaxed)
    ));
    let mut file =
        crate::platform::fs::create_new_beneath(&root, &name, true).map_err(|e| e.to_string())?;
    file.write_all(&bytes)
        .and_then(|_| crate::platform::fs::sync_file(&file))
        .map_err(|e| e.to_string())
}

/// Enforces the private record budget (at most 31 existing records and 16 MiB in total, pruning
/// oldest first) before one more record of `incoming` bytes is written.
fn prune_records(dir: &Path, incoming: usize) -> Result<(), String> {
    let mut records = Vec::new();
    let mut total = incoming;
    for entry in std::fs::read_dir(dir).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.starts_with("edit-regression-") || !name.ends_with(".json") {
            continue;
        }
        let metadata = std::fs::symlink_metadata(entry.path()).map_err(|e| e.to_string())?;
        if !metadata.is_file() || metadata.file_type().is_symlink() {
            return Err("unexpected entry in edit blackbox".into());
        }
        total = total.saturating_add(metadata.len() as usize);
        records.push((
            metadata.modified().ok(),
            entry.path(),
            metadata.len() as usize,
        ));
        if records.len() > 64 {
            return Err("edit blackbox contains too many records to prune safely".into());
        }
    }
    records.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    while records.len() >= 32 || total > 16 * 1024 * 1024 {
        if records.is_empty() {
            return Err("edit blackbox byte budget exceeded".into());
        }
        let (_, path, len) = records.remove(0);
        std::fs::remove_file(path).map_err(|e| e.to_string())?;
        total = total.saturating_sub(len);
    }
    Ok(())
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod writes;
