//! Placement checks for stale-tag recovery, owned by `dial-hashline`. Dial supplies the grammar
//! (`syntax::enclosing_constructs`) and its fast edit-distance similarity.

use crate::tools::edit::edit_native::fuzzy;
use crate::tools::edit::syntax::{self, Enclosing};
use dial_hashline::Edit;
use dial_hashline::recovery::Structure;
use std::collections::BTreeMap;
use std::path::Path;

/// Tree-sitter enclosing constructs where a grammar is linked, indentation otherwise.
struct Grammar;

impl Structure for Grammar {
    fn enclosing(
        &self,
        path: &Path,
        source: &str,
        lines: &[usize],
    ) -> Option<BTreeMap<usize, Vec<Enclosing>>> {
        syntax::enclosing_constructs(path, source, lines)
    }
    fn similarity(&self, a: &str, b: &str) -> f64 {
        fuzzy::similarity(a, b)
    }
}

/// `Ok` when the remapped edits still belong where they were authored, else the reason they do not.
pub(super) fn check(
    path: &Path,
    base: &[String],
    cur: &[String],
    authored: &[Edit],
    remapped: &[Edit],
) -> Result<(), &'static str> {
    dial_hashline::recovery::check(&Grammar, path, base, cur, authored, remapped)
}

#[cfg(test)]
mod tests;
