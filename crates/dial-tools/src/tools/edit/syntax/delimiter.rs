//! A single punctuation restoration backed by the last working source, not a search for any parseable edit.
use super::{Parsed, Path, Tree};
use std::ops::Range;

pub(super) const MAX_SOURCE_BYTES: usize = 64 * 1024;

/// Called only for a clean → broken parse. Align the unchanged suffix once: the first
/// old byte to its left must be a syntactic separator or closer, not punctuation inside a literal.
/// Abstain unless restoring it leaves exactly one local leaf substitution inside the
/// same delimited construct. In particular, never repair a pure deletion back to `before`.
pub(super) fn restore(path: &Path, before: &str, proposed: &str, prior: &Parsed) -> Option<String> {
    if before.len().max(proposed.len()) > MAX_SOURCE_BYTES {
        return None;
    }
    let suffix = before
        .bytes()
        .rev()
        .zip(proposed.bytes().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let old_at = before.len().checked_sub(suffix + 1)?;
    let token = char::from(before.as_bytes()[old_at]);
    if !matches!(token, ')' | ']' | '}' | ',' | ';' | ':')
        || before.as_bytes().get(old_at + 1) == Some(&(token as u8))
    {
        return None;
    }
    let at = proposed.len() - suffix;
    if !proposed.is_char_boundary(at) {
        return None;
    }
    let mut text = proposed.to_owned();
    // A wrong closing bracket may occupy the lost closer's position. Never replace
    // another kind of byte or search alternate positions for a parseable answer.
    if matches!(token, ')' | ']' | '}')
        && text[..at].ends_with([')', ']', '}'])
        && text.as_bytes()[..at].last() != before.as_bytes()[..old_at].last()
    {
        text.remove(at - 1);
    }
    let at = text.len() - suffix;
    text.insert(at, token);
    let changed = before.bytes().zip(text.bytes()).position(|(a, b)| a != b)?;
    if changed >= old_at || changed >= at {
        return None;
    }
    // A comma or colon must not split an authored token, even when the split
    // would reconstruct a valid tree (e.g. Python's invalid leading zeros).
    if matches!(token, ',' | ':') && !text[at + 1..].starts_with(char::is_whitespace) {
        return None;
    }
    let old = evidence(&prior.tree, old_at, changed, token)?;
    let fixed = Parsed::parse(path, &text).ok()?;
    if !fixed.errors.is_empty() || ambiguous_grouping(&fixed.tree, at) {
        return None;
    }
    if matches!(token, ')' | ']' | '}') {
        // A postfix, another argument or an operator could belong on either
        // side of the closer. Only accept a statement boundary or a comment.
        let tail = text[at + 1..].trim_start_matches([' ', '\t']);
        if !tail.is_empty() && !tail.starts_with([';', '\n', '\r']) {
            let next = text.len() - tail.len();
            let root = fixed.tree.root().get_inner_node();
            let node = root.descendant_for_byte_range(next, next + 1)?;
            if !matches!(node.kind(), "comment" | "line_comment") {
                return None;
            }
        }
    }
    let new = evidence(&fixed.tree, at, changed, token)?;
    if old.owner != new.owner
        || old.leaf.start != new.leaf.start
        || old.kind != new.kind
        || before[old.leaf.end..] != text[new.leaf.end..]
    {
        return None;
    }
    Some(text)
}

struct Evidence {
    owner: (String, usize),
    leaf: Range<usize>,
    kind: String,
}

fn evidence(tree: &Tree, at: usize, changed: usize, token: char) -> Option<Evidence> {
    let root = tree.root().get_inner_node();
    if root.has_error() {
        return None;
    }
    let close = root.descendant_for_byte_range(at, at + 1)?;
    let owner = close.parent()?;
    if close.is_named()
        || close.byte_range() != (at..at + 1)
        || close.kind().as_bytes() != [token as u8]
    {
        return None;
    }
    let supported = match token {
        ')' | ']' | '}' => {
            matches!(
                (owner.child(0)?.kind(), token),
                ("(", ')') | ("[", ']') | ("{", '}')
            ) && owner.end_byte() == close.end_byte()
        }
        ',' => matches!(
            owner.kind(),
            "arguments" | "argument_list" | "array" | "list" | "array_expression"
        ),
        ';' => owner.kind() == "let_declaration" && owner.end_byte() == close.end_byte(),
        ':' => matches!(
            owner.kind(),
            "function_definition" | "if_statement" | "while_statement" | "for_statement"
        ),
        _ => false,
    };
    if !supported {
        return None;
    }
    if changed <= owner.start_byte() || changed >= close.start_byte() {
        return None;
    }
    let leaf = owner.descendant_for_byte_range(changed, changed + 1)?;
    if leaf.child_count() != 0 || leaf.start_position().row != close.start_position().row {
        return None;
    }
    let kind = match leaf.kind() {
        k @ ("identifier" | "integer" | "integer_literal" | "number") => k,
        _ => return None,
    };
    // Require a simple operand immediately inside the restored boundary.
    // In particular f(x.y and f(x,y could close before the dot or comma.
    let parent = leaf.parent()?;
    let direct = parent == owner;
    let simple = match (token, owner.kind()) {
        (')', "arguments" | "argument_list") => {
            owner.named_child_count() == 1
                && (direct
                    || (matches!(parent.kind(), "list" | "array" | "array_expression")
                        && parent.parent() == Some(owner)))
        }
        // `[x, y` can also mean `[x], y`. In a JS variable declarator the
        // outer comma would instead start another declaration, not a tuple.
        (']', "list" | "array" | "array_expression") => {
            direct
                && (owner.named_child_count() == 1
                    || (owner.kind() == "array" && owner.parent()?.kind() == "variable_declarator"))
        }
        ('}', "dictionary") => {
            parent.kind() == "pair"
                && parent.parent() == Some(owner)
                && parent.child_by_field_name("value") == Some(leaf)
        }
        (',' | ';' | ':', _) => direct && leaf.end_byte() == at,
        _ => false,
    };
    if !simple {
        return None;
    }
    Some(Evidence {
        owner: (owner.kind().to_owned(), owner.start_byte()),
        leaf: leaf.byte_range(),
        kind: kind.to_owned(),
    })
}

/// `abs(a+b` could mean either `abs(a)+b` or `abs(a+b)`. Reject both
/// placements even if an old delimiter or a coach suggests one. Check the
/// last argument and the containing expression, not operator bytes in strings.
fn ambiguous_grouping(tree: &Tree, at: usize) -> bool {
    let root = tree.root().get_inner_node();
    let Some(close) = root.descendant_for_byte_range(at, at + 1) else {
        return true;
    };
    if !matches!(close.kind(), ")" | "]" | "}") {
        return false;
    }
    let operation = |kind: &str| {
        matches!(
            kind,
            "binary_operator"
                | "binary_expression"
                | "boolean_operator"
                | "comparison_operator"
                | "conditional_expression"
                | "ternary_expression"
        )
    };
    if close
        .prev_named_sibling()
        .is_some_and(|n| operation(n.kind()))
    {
        return true;
    }
    let Some(owner) = close.parent() else {
        return true;
    };
    // Argument lists have an intervening call node; grouping and array
    // expressions sit directly below their enclosing operation.
    let expression = match owner.kind() {
        "arguments" | "argument_list" => owner.parent().unwrap_or(owner),
        _ => owner,
    };
    expression.parent().is_some_and(|n| operation(n.kind()))
}

/// A coach may supply missing syntax, never replace authored bytes. Check the actual
/// tokens in the full reparse: punctuation inside a literal or comment isn't syntax.
pub(super) fn coach_insertions(
    path: &Path,
    proposed: &str,
    broken: &Tree,
    fixed: &str,
    tree: &Tree,
) -> bool {
    let count = fixed.len().saturating_sub(proposed.len());
    if !(1..=4).contains(&count) {
        return false;
    }
    let mut insertions = Vec::with_capacity(count);
    let root = tree.root().get_inner_node();
    let original = broken.root().get_inner_node();
    let mut authored = proposed.bytes().peekable();
    for (at, byte) in fixed.bytes().enumerate() {
        if authored.next_if_eq(&byte).is_some() {
            continue;
        }
        if insertions.len() == count {
            return false;
        }
        let offset = proposed.len() - authored.len();
        // Don't split a single authored token (for example `limit` into `li,mit`).
        if offset > 0
            && offset < proposed.len()
            && original
                .descendant_for_byte_range(offset - 1, offset + 1)
                .is_none_or(|node| node.child_count() == 0)
        {
            return false;
        }
        if !matches!(byte, b')' | b']' | b'}' | b',' | b';' | b':')
            || !root
                .descendant_for_byte_range(at, at + 1)
                .is_some_and(|node| {
                    !node.is_named()
                        && node.kind().as_bytes() == [byte]
                        && node.byte_range() == (at..at + 1)
                })
        {
            return false;
        }
        if ambiguous_grouping(tree, at) {
            return false;
        }
        insertions.push(at);
    }
    if authored.next().is_some() {
        return false;
    }
    // A single insertion was necessary: we already parsed the broken proposal.
    // For multiple insertions, reject optional punctuation (e.g. turning a
    // parenthesized expression into a singleton tuple while fixing its closer).
    if insertions.len() == 1 {
        return true;
    }
    fixed.len() * insertions.len() <= 4 * 1024 * 1024
        && insertions.into_iter().all(|at| {
            let mut trial = fixed.to_owned();
            trial.remove(at);
            Parsed::parse(path, &trial).is_ok_and(|p| !p.errors.is_empty())
        })
}
