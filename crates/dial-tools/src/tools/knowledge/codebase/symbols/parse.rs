//! One syntax pass over a source file: what it declares, which names it uses and where. Purely
//! structural (tree-sitter); a used name is not resolved to the declaration it refers to.
use crate::tools::code::navigation;
use ast_grep_core::{AstGrep, Doc, Language, Node};
use ast_grep_language::SupportLang;
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    path::Path,
};

/// Declarations kept per file; generated files can hold many more.
const MAX_SYMBOLS: usize = 4000;
/// Longest declared or used name worth indexing.
const MAX_NAME: usize = 128;
/// Shorter used names are almost always locals.
const MIN_USED_NAME: usize = 3;
const MAX_HEADER_CHARS: usize = 240;
/// Stored header bytes; the fingerprint still covers anything longer.
const MAX_HEADER_BYTES: usize = 2048;
const MAX_DOC_CHARS: usize = 240;
/// Mean bytes per line above which a file is minified or generated data, not source to navigate.
const MINIFIED_MEAN_LINE: usize = 400;

/// Languages that share names: a use in one can refer to a declaration in another of its family.
pub(super) fn family(path: &Path) -> Option<&'static str> {
    use SupportLang as L;
    Some(match SupportLang::from_path(path)? {
        L::Rust => "rust",
        L::Python => "python",
        L::JavaScript | L::TypeScript | L::Tsx => "js",
        L::Go => "go",
        L::C | L::Cpp => "c",
        L::Java | L::Kotlin | L::Scala => "jvm",
        L::CSharp => "csharp",
        L::Swift => "swift",
        L::Ruby => "ruby",
        L::Php => "php",
        _ => return None,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Function,
    Type,
    Constant,
    Macro,
}
impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Function => "function",
            Self::Type => "type",
            Self::Constant => "constant",
            Self::Macro => "macro",
        }
    }
    pub fn from_label(label: &str) -> Self {
        match label {
            "function" => Self::Function,
            "type" => Self::Type,
            "constant" => Self::Constant,
            _ => Self::Macro,
        }
    }
}

#[derive(Debug, Clone)]
pub(super) struct Symbol {
    pub name: String,
    /// The type, trait or class a member belongs to.
    pub owner: Option<String>,
    pub kind: Kind,
    /// 1-based inclusive lines.
    pub start: usize,
    pub end: usize,
    /// Source before the body or value, whitespace-normalized.
    pub header: String,
    pub doc: String,
    /// Can run or be required without its name being written: a test, a handler registered by an
    /// attribute, a trait or base-class member, an entry point. Not evidence either way of use.
    pub implicit: bool,
    /// Hash of the declaration's own tokens. Comments and layout do not count, nor do the
    /// members of a type, which are symbols themselves. Stored, so it must not vary between builds.
    pub fingerprint: u64,
    /// Source span while parsing; not stored.
    pub bytes: std::ops::Range<usize>,
}
impl Symbol {
    pub fn qualified(&self) -> String {
        match &self.owner {
            Some(owner) => format!("{owner}::{}", self.name),
            None => self.name.clone(),
        }
    }
    pub fn clipped_header(&self) -> String {
        self.header.chars().take(MAX_HEADER_CHARS).collect()
    }
}

#[derive(Debug, Default)]
pub(super) struct Parsed {
    pub symbols: Vec<Symbol>,
    /// Used names with their 1-based lines, excluding each declaration's own name.
    pub uses: BTreeMap<String, Vec<usize>>,
}

fn kind_of(kind: &str) -> Option<Kind> {
    Some(match kind {
        "function_item"
        | "function_signature_item"
        | "function_definition"
        | "function_declaration"
        | "generator_function_declaration"
        | "method_declaration"
        | "method_definition"
        | "method_signature"
        | "abstract_method_signature"
        | "constructor_declaration"
        | "method"
        | "singleton_method" => Kind::Function,
        "struct_item"
        | "union_item"
        | "enum_item"
        | "trait_item"
        | "type_item"
        | "class_definition"
        | "class_declaration"
        | "abstract_class_declaration"
        | "interface_declaration"
        | "enum_declaration"
        | "record_declaration"
        | "struct_declaration"
        | "object_declaration"
        | "object_definition"
        | "trait_definition"
        | "trait_declaration"
        | "protocol_declaration"
        | "type_alias_declaration"
        | "type_spec"
        | "class_specifier"
        | "struct_specifier"
        | "enum_specifier"
        | "class"
        | "module" => Kind::Type,
        "const_item" | "static_item" | "const_spec" => Kind::Constant,
        "macro_definition" => Kind::Macro,
        _ => return None,
    })
}

/// `const name = () => …` declares a function; other module-level bindings declare constants.
fn variable_kind<D: Doc>(node: &Node<D>) -> Option<Kind> {
    if node.field("value").is_some_and(|value| {
        matches!(
            value.kind().as_ref(),
            "arrow_function" | "function_expression" | "function"
        )
    }) {
        return Some(Kind::Function);
    }
    let holder = node.parent()?.parent()?;
    matches!(holder.kind().as_ref(), "program" | "export_statement").then_some(Kind::Constant)
}

/// The node holding a declaration's name. C-family names sit inside nested declarators.
fn name_node<'r, D: Doc>(node: &Node<'r, D>) -> Option<Node<'r, D>> {
    if let Some(name) = node.field("name") {
        return Some(name);
    }
    if let Some(mut inner) = node.field("declarator") {
        while let Some(next) = inner.field("declarator") {
            inner = next;
        }
        return Some(inner);
    }
    node.children()
        .find(|child| child.is_leaf() && child.kind().ends_with("identifier"))
}

/// A type's bare name: no path, generics, references or whitespace.
fn bare_type(text: &str) -> Option<String> {
    let text = text.split('<').next()?.trim();
    let name = text
        .rsplit(|c: char| !(c.is_alphanumeric() || c == '_'))
        .find(|part| !part.is_empty())?;
    Some(name.to_owned())
}

fn owner_of<D: Doc>(node: &Node<D>) -> Option<String> {
    // A Go method names its type in the receiver rather than by nesting.
    if let Some(receiver) = node.field("receiver") {
        return bare_type(&receiver.text());
    }
    for ancestor in node.ancestors() {
        let kind = ancestor.kind();
        if kind == "impl_item" {
            return bare_type(&ancestor.field("type")?.text());
        }
        match kind_of(&kind) {
            Some(Kind::Type) => {
                if let Some(name) = name_node(&ancestor) {
                    return bare_type(&name.text());
                }
            }
            Some(Kind::Function) => return None,
            _ => {}
        }
    }
    None
}

/// Comment text directly above a declaration (attributes and decorators skipped), or a Python
/// docstring directly below its header.
fn doc_text(lines: &[&str], start: usize, end: usize) -> String {
    let mut found = Vec::new();
    for line in lines[..start - 1].iter().rev().take(40) {
        let line = line.trim();
        if line.starts_with("#[") || line.starts_with('@') {
            continue;
        }
        if !["//", "#", "/*", "*"]
            .iter()
            .any(|mark| line.starts_with(mark))
        {
            break;
        }
        found.push(line.trim_matches(|c: char| "/*#!".contains(c) || c.is_whitespace()));
    }
    found.reverse();
    if found.is_empty()
        && let Some(line) = lines[start..end.min(lines.len())]
            .iter()
            .take(8)
            .map(|line| line.trim())
            .find(|line| line.starts_with("\"\"\""))
    {
        found.push(line.trim_matches('"'));
    }
    found.join(" ").trim().chars().take(MAX_DOC_CHARS).collect()
}

/// Attributes and decorators. JSX attributes and Python member access have similar node names.
fn is_marker(kind: &str, family: &str) -> bool {
    matches!(
        kind,
        "attribute_item"
            | "inner_attribute_item"
            | "decorator"
            | "annotation"
            | "marker_annotation"
            | "attribute_list"
    ) || (kind == "attribute" && family == "swift")
}

/// `#[cfg(test)]`, `#[cfg(any(test, …))]` or `#[cfg(doctest)]`: code that exists for tests.
fn test_only_marker(text: &str) -> bool {
    text.trim_start_matches(['#', '[', ' ']).starts_with("cfg(")
        && !text.contains("not(")
        && text
            .split(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '"')))
            .any(|word| matches!(word, "test" | "doctest"))
}

/// Attributes, decorators and comments directly above a declaration.
fn markers_above<'r, D: Doc>(
    node: &Node<'r, D>,
    family: &'static str,
) -> impl Iterator<Item = Node<'r, D>> {
    std::iter::successors(node.prev(), |sibling| sibling.prev())
        .take_while(move |sibling| {
            is_marker(&sibling.kind(), family) || sibling.kind().contains("comment")
        })
        .filter(move |sibling| is_marker(&sibling.kind(), family))
}

/// Whether an attribute or decorator only describes the declaration. Any other may register it
/// somewhere, as `#[test]` and `@app.route` do.
fn descriptive_marker(text: &str) -> bool {
    let path: &str = text
        .trim_start_matches(['#', '[', '@', '!', ' '])
        .split(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | ':' | '.')))
        .next()
        .unwrap_or_default();
    matches!(
        path,
        "allow"
            | "warn"
            | "deny"
            | "forbid"
            | "expect"
            | "cfg"
            | "doc"
            | "inline"
            | "cold"
            | "must_use"
            | "derive"
            | "track_caller"
            | "non_exhaustive"
            | "repr"
            | "deprecated"
            | "serde"
            | "default"
            | "target_feature"
            | "staticmethod"
            | "classmethod"
            | "property"
            | "cached_property"
            | "functools.cached_property"
            | "functools.cache"
            | "functools.lru_cache"
            | "dataclass"
            | "dataclasses.dataclass"
            | "contextmanager"
            | "contextlib.contextmanager"
    )
}

/// See [`Symbol::implicit`]. Unsure cases count as implicit, so they are never called unused.
fn is_implicit<D: Doc>(node: &Node<D>, name: &str, member: bool, family: &'static str) -> bool {
    // Names the use index leaves out cannot be judged by it.
    if name.len() < MIN_USED_NAME
        || !name.chars().all(|c| c.is_alphanumeric() || c == '_')
        || matches!(name, "main" | "constructor")
        || (name.starts_with("__") && name.ends_with("__"))
    {
        return true;
    }
    let registers =
        |marker: &Node<D>| is_marker(&marker.kind(), family) && !descriptive_marker(&marker.text());
    if markers_above(node, family).any(|marker| registers(&marker)) {
        return true;
    }
    if family == "rust"
        && std::iter::once(node.clone())
            .chain(node.ancestors())
            .any(|scope| {
                markers_above(&scope, family).any(|marker| test_only_marker(&marker.text()))
            })
    {
        return true;
    }
    if node.children().any(|child| {
        registers(&child)
            || (child.kind() == "modifiers" && child.children().any(|inner| registers(&inner)))
    }) {
        return true;
    }
    if let Some(parent) = node.parent()
        && matches!(
            parent.kind().as_ref(),
            "decorated_definition" | "export_statement"
        )
        && parent
            .children()
            .any(|child| child.kind() == "default" || registers(&child))
    {
        return true;
    }
    let kind = node.kind();
    if !member {
        // An object literal's method answers to whatever interface the object is passed as.
        return kind == "method_definition";
    }
    let holder = node.ancestors().find(|ancestor| {
        ancestor.kind() == "impl_item" || kind_of(&ancestor.kind()) == Some(Kind::Type)
    });
    match (family, holder) {
        ("rust", Some(holder)) => holder.field("trait").is_some(),
        ("python", Some(holder)) => holder.field("superclasses").is_some(),
        ("js", Some(holder)) => {
            kind.ends_with("method_signature")
                || holder
                    .children()
                    .any(|child| child.kind() == "class_heritage")
        }
        // Interfaces are satisfied implicitly or through annotations this pass does not judge.
        _ => true,
    }
}

/// Names a string literal refers to: a path in an attribute, such as
/// `#[serde(default = "limits::small")]`, or arguments captured by a Rust format string.
fn names_in_string(text: &str, attribute: bool, family: &str) -> Vec<String> {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let usable = |name: &&str| {
        (MIN_USED_NAME..=MAX_NAME).contains(&name.len())
            && !name.starts_with(|c: char| c.is_ascii_digit())
    };
    let text = text.trim_matches('"');
    if attribute {
        if text.contains(char::is_whitespace) {
            return Vec::new();
        }
        return text
            .split(|c| !word(c))
            .filter(usable)
            .map(str::to_owned)
            .collect();
    }
    if family != "rust" {
        return Vec::new();
    }
    text.split('{')
        .skip(1)
        .filter_map(|rest| {
            let end = rest.find(|c| !word(c))?;
            rest[end..].starts_with(['}', ':']).then_some(&rest[..end])
        })
        .filter(usable)
        .map(str::to_owned)
        .collect()
}

/// `None` when no supported grammar applies. Minified files parse to nothing.
pub(super) fn parse(path: &Path, text: &str) -> Option<Parsed> {
    let family = family(path)?;
    let lines: Vec<&str> = text.lines().collect();
    let mut parsed = Parsed::default();
    if text.len() / lines.len().max(1) > MINIFIED_MEAN_LINE {
        return Some(parsed);
    }
    let tree = AstGrep::try_new(text, SupportLang::from_path(path)?).ok()?;
    let mut declared_at = HashSet::new();
    let mut tokens = Vec::new();
    // Nodes arrive in source order, so one end position tells whether a leaf is in an attribute.
    let mut marker_end = 0;
    for node in tree.root().dfs() {
        let node_kind = node.kind();
        if is_marker(&node_kind, family) {
            marker_end = marker_end.max(node.range().end);
        }
        if node.is_leaf() {
            if node_kind.contains("comment") || node_kind == "//" {
                continue;
            }
            let range = node.range();
            if (node_kind.ends_with("identifier") || matches!(&*node_kind, "constant" | "name"))
                && !declared_at.contains(&range.start)
                && (MIN_USED_NAME..=MAX_NAME).contains(&range.len())
            {
                parsed
                    .uses
                    .entry(node.text().into_owned())
                    .or_default()
                    .push(node.start_pos().line() + 1);
            } else if node_kind.contains("string") {
                let line = node.start_pos().line() + 1;
                for name in names_in_string(&node.text(), range.start < marker_end, family) {
                    parsed.uses.entry(name).or_default().push(line);
                }
            }
            tokens.push(range);
            continue;
        }
        let kind = if node_kind == "variable_declarator" && family == "js" {
            variable_kind(&node)
        } else {
            kind_of(&node_kind)
        };
        let Some(kind) = kind else { continue };
        let body = node.field("body");
        // `struct Foo x;` in C mentions a type; only a body declares one.
        if node_kind.ends_with("_specifier") && body.is_none() {
            continue;
        }
        let Some(name_node) = name_node(&node) else {
            continue;
        };
        let full = name_node.text();
        let (outer, name) = full
            .rsplit_once("::")
            .map_or((None, full.as_ref()), |(outer, name)| (Some(outer), name));
        if name.is_empty()
            || name.len() > MAX_NAME
            || !name
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '_' | '$' | '?' | '!' | '#' | '~'))
        {
            continue;
        }
        declared_at.insert(name_node.range().end - name.len());
        if parsed.symbols.len() == MAX_SYMBOLS {
            continue;
        }
        let bytes = node.range();
        let start = node.start_pos().line() + 1;
        let end = node.end_pos().line() + 1;
        let header_end = body
            .or_else(|| match kind {
                Kind::Constant => node.field("value"),
                _ => node.field("value")?.field("body"),
            })
            .map_or(bytes.end, |body| body.range().start);
        let mut header = text[bytes.start..header_end]
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        header.truncate(header.floor_char_boundary(MAX_HEADER_BYTES));
        let owner = outer.and_then(bare_type).or_else(|| owner_of(&node));
        parsed.symbols.push(Symbol {
            name: name.to_owned(),
            implicit: is_implicit(&node, name, owner.is_some(), family),
            owner,
            kind,
            start,
            end,
            header,
            doc: doc_text(&lines, start, end),
            fingerprint: 0,
            bytes,
        });
    }
    fingerprint(&mut parsed.symbols, &tokens, text, family == "python");
    Some(parsed)
}

/// FNV-1a over one token and a separator.
fn mix(hash: u64, token: &[u8]) -> u64 {
    token.iter().chain(&[0xff]).fold(hash, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

fn fingerprint(
    symbols: &mut [Symbol],
    tokens: &[std::ops::Range<usize>],
    text: &str,
    indentation: bool,
) {
    let spans: Vec<_> = symbols
        .iter()
        .map(|symbol| (symbol.kind, symbol.bytes.clone()))
        .collect();
    for (index, symbol) in symbols.iter_mut().enumerate() {
        let mut hash = 0xcbf2_9ce4_8422_2325;
        // Preorder: a declaration's members directly follow it.
        let mut members = spans[index + 1..]
            .iter()
            .take_while(|(_, span)| span.start < symbol.bytes.end)
            .filter(|_| symbol.kind == Kind::Type)
            .peekable();
        let from = tokens.partition_point(|token| token.start < symbol.bytes.start);
        for token in tokens[from..]
            .iter()
            .take_while(|token| token.end <= symbol.bytes.end)
        {
            while members
                .next_if(|(_, span)| span.end <= token.start)
                .is_some()
            {}
            if members
                .peek()
                .is_some_and(|(_, span)| span.start <= token.start)
            {
                continue;
            }
            // Indentation is structure in Python, and no token carries it.
            if indentation {
                let line = text[..token.start].rfind('\n').map_or(0, |at| at + 1);
                if text[line..token.start].trim().is_empty() {
                    hash = mix(hash, &((token.start - line) as u64).to_le_bytes());
                }
            }
            hash = mix(hash, &text.as_bytes()[token.clone()]);
        }
        symbol.fingerprint = hash;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Change {
    Removed,
    Signature,
    Body,
}
impl Change {
    pub fn label(self) -> &'static str {
        match self {
            Self::Removed => "removed or renamed",
            Self::Signature => "signature changed",
            Self::Body => "body changed",
        }
    }
}

/// Declarations of `before` that `after` no longer has in the same form, most disruptive first.
/// New declarations are left out: nothing can depend on them yet.
pub(super) fn changes(before: &Parsed, after: &Parsed) -> Vec<(Change, Symbol)> {
    fn grouped(parsed: &Parsed) -> BTreeMap<String, Vec<&Symbol>> {
        let mut groups: BTreeMap<String, Vec<&Symbol>> = BTreeMap::new();
        for symbol in &parsed.symbols {
            groups.entry(symbol.qualified()).or_default().push(symbol);
        }
        groups
    }
    let after = grouped(after);
    let mut found = Vec::new();
    for (name, old) in grouped(before) {
        // One name can have several declarations, such as per-platform variants: compare them all.
        let change = match after.get(&name) {
            None => Change::Removed,
            Some(new) => {
                let headers = |all: &[&Symbol]| {
                    all.iter()
                        .map(|s| s.header.clone())
                        .collect::<BTreeSet<_>>()
                };
                let bodies =
                    |all: &[&Symbol]| all.iter().map(|s| s.fingerprint).collect::<BTreeSet<_>>();
                if headers(&old) != headers(new) {
                    Change::Signature
                } else if bodies(&old) != bodies(new) {
                    Change::Body
                } else {
                    continue;
                }
            }
        };
        found.push((change, old[0].clone()));
    }
    found.sort_by_key(|(change, symbol)| (*change, symbol.start));
    found
}

/// Normalized words a symbol can be found by: its name, then everything else known about it.
pub(super) fn search_text(symbol: &Symbol, path: &str) -> (String, String) {
    let words = |text: &str| {
        navigation::search_terms(text)
            .into_iter()
            .collect::<Vec<_>>()
            .join(" ")
    };
    (
        words(&symbol.name),
        words(&format!(
            "{} {} {} {path}",
            symbol.owner.as_deref().unwrap_or(""),
            symbol.header,
            symbol.doc
        )),
    )
}

#[cfg(test)]
mod tests;
