//! Deterministic repository retrieval: lexical evidence and actual syntax declarations, not embeddings.
mod cache;
mod related;
pub(in crate::tools) use related::sensitive_path;
mod semantic;
mod sources;
mod vector;
use crate::config::types::Config;
use crate::tools::fs::walk::Walk;
use crate::tools::integrations::ext::{Tool, ToolContext};
use crate::tools::{ToolOutput, Workspace, opt_str, opt_u64, req_str, tool_schema};
use ast_grep_core::{AstGrep, Language};
use ast_grep_language::SupportLang;
pub use semantic::{SemanticRequest, semantic_request};
use serde_json::{Value, json};
pub use sources::{MEMORY_MAX_BYTES, RankedSources, SearchSourceFailure, SourceResult};
use std::{
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet, BinaryHeap},
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

const MAX_FILE: u64 = 2 * 1024 * 1024;
const MAX_TOTAL: u64 = 64 * 1024 * 1024;
const MAX_OUTPUT: usize = 20 * 1024;
const FIND_PARALLEL_BATCH: usize = 64;
const FIND_PARALLEL_MIN_FILES: usize = 16;
const MAX_FIND_WORKERS: usize = 8;
/// Behavior rows from one file: nearby spans merge, and at most this many rows show.
const NEAR_LINES: usize = 3;
const MAX_ROWS_PER_FILE: usize = 3;

pub fn tools(config: &Config) -> Vec<Arc<dyn Tool>> {
    let embedding = match crate::storage::memory_backend::shared_embedder(config) {
        Ok(Some(shared)) => EmbeddingSlot {
            local: shared.local,
            endpoint: shared.base_url.clone(),
            embedder: Mutex::new(Some(shared.embedder)),
            error: None,
        },
        Ok(None) => EmbeddingSlot::unavailable(
            "ranking=embedding needs an embedding model: assign the embedding model role (/roles, or `/setup embeddings` for a local Ollama model) or set memory.semantic.embedding_base_url and embedding_model".into(),
        ),
        Err(error) => EmbeddingSlot::unavailable(format!(
            "ranking=embedding is unavailable: {error:#}"
        )),
    };
    vec![Arc::new(Find {
        lsp: Arc::new(super::lsp::LspTool::new(&config.lsp)),
        embedding: Arc::new(embedding),
    })]
}
/// The embedding route `ranking=embedding` uses, shared by forked sessions.
struct EmbeddingSlot {
    embedder: Mutex<Option<Box<dyn crate::storage::memory_backend::Embedder>>>,
    /// The endpoint is loopback, so source never leaves the machine.
    local: bool,
    endpoint: String,
    error: Option<String>,
}
impl EmbeddingSlot {
    fn unavailable(error: String) -> Self {
        Self {
            embedder: Mutex::new(None),
            local: false,
            endpoint: String::new(),
            error: Some(error),
        }
    }
}
fn embedding_ranking(args: &Value) -> bool {
    args.get("ranking").and_then(Value::as_str) == Some("embedding")
}
struct Find {
    lsp: Arc<dyn Tool>,
    embedding: Arc<EmbeddingSlot>,
}
impl Tool for Find {
    fn fork_session(&self) -> Option<Arc<dyn Tool>> {
        Some(Arc::new(Self {
            lsp: self.lsp.fork_session()?,
            embedding: Arc::clone(&self.embedding),
        }))
    }
    fn name(&self) -> &str {
        "find"
    }
    fn schema(&self) -> Value {
        tool_schema(
            "find",
            "Find code when you don't know its name or location: describe the behavior (default), or give exact text or path words. For known identifiers use action=text. Use code_context for compact lexical snippets (max 12). Edit directly from complete numbered rows; read the file first if you only have its path.",
            json!({
                "query": {"type":"string", "description":"Behavior, quoted phrases, exact text, or path words: all match the path, at least one overlaps the basename; case/order ignored"},
                "path": {"type":"string", "description":"File/directory scope, default workspace"},
                "mode": {"type":"string", "enum":["behavior", "exact", "path", "code_context"], "description":"Search mode: behavior (default), exact, path, or code_context (max limit 12)."},
                "ranking": {"type":"string", "enum":["lexical", "semantic", "embedding"], "description":"Behavior mode only (default lexical)."},
                "keywords": {"type":"array", "items":{"type":"string"}, "description":"Optional known literal terms to boost in behavior mode"},
                "lsp_path": {"type":"string", "description":"Source file selecting a language server for symbol metadata; startup needs approval"},
                "lsp_query": {"type":"string", "description":"Exact symbol for language-server metadata (default query)"},
                "related": {"type":"boolean", "description":"Include related evidence (default true in behavior mode, false in exact)"},
                "sources": {"type":"array", "minItems":1, "maxItems":2, "items":{"type":"string", "enum":["workspace", "project_memory"]}, "description":"Ranked modes only; omit for workspace only. Project memory requires its own authorization."},
                "limit": {"type":"integer", "minimum":1, "maximum":100, "description":"Maximum results (1..100; max 12 in code_context mode)."}
            }),
            &["query"],
        )
    }
    fn resources(
        &self,
        ws: &Workspace,
        args: &Value,
    ) -> Option<crate::tools::surface::resources::Access> {
        if let Some(sources) = RankedSources::parse(args).ok().flatten()
            && !sources.workspace()
        {
            return None;
        }
        let mut reads = Vec::new();
        if let Some(path) = args.get("path").and_then(Value::as_str) {
            reads.push(std::path::PathBuf::from(path));
        } else {
            reads.push(ws.root().to_path_buf());
        }
        if let Some(lsp_path) = args.get("lsp_path").and_then(Value::as_str) {
            reads.push(std::path::PathBuf::from(lsp_path));
        }
        Some(crate::tools::surface::resources::Access {
            reads,
            writes: Vec::new(),
        })
    }
    fn needs_approval(&self, args: &Value) -> bool {
        if args["mode"] == "path" {
            return false; // Name lookup cannot invoke a model or language server.
        }
        // Embedding search sends file contents to the embedding endpoint: off-machine needs approval.
        (embedding_ranking(args) && !self.embedding.local)
            || lsp_args(args)
                .ok()
                .flatten()
                .is_some_and(|args| self.lsp.needs_approval(&args))
    }
    fn call(&self, ctx: &ToolContext, args: &Value) -> ToolOutput {
        match RankedSources::parse(args) {
            Ok(Some(sources)) => {
                return sources.render(
                    sources
                        .workspace()
                        .then(|| self.call(ctx, &sources.workspace_args(args))),
                    sources.project_memory().then(|| {
                        Err(SearchSourceFailure::unavailable(
                            "project memory requires the live execution controller",
                        ))
                    }),
                );
            }
            Ok(None) => {}
            Err(error) => return ToolOutput::err(error),
        }
        if args["mode"] == "path" {
            return match path_find(ctx.workspace, args) {
                Ok(text) => ToolOutput::ok(text),
                Err(error) => ToolOutput::err(error),
            };
        }
        if args["mode"] == "code_context" {
            if args
                .get("ranking")
                .is_some_and(|v| !v.is_null() && v != "lexical")
            {
                return ToolOutput::err("code_context only supports local lexical ranking");
            }
            let limit = match opt_u64(args, "limit") {
                Ok(None) => 6,
                Ok(Some(limit @ 1..=12)) => limit,
                Ok(Some(_)) => return ToolOutput::err("code_context limit must be 1..=12"),
                Err(error) => return ToolOutput::err(error),
            };
            let mut local = args.clone();
            local["mode"] = json!("behavior");
            local["limit"] = json!(limit);
            let mut output = self.call(ctx, &local);
            if let Some(data) = output.data.as_mut() {
                data["find"]["mode"] = json!("code_context");
            }
            return output;
        }
        if embedding_ranking(args) {
            if let Some(error) = &self.embedding.error {
                return ToolOutput::err(error.clone());
            }
            let prepared = match vector::prepare(ctx.workspace, args) {
                Ok(prepared) => prepared,
                Err(error) => return ToolOutput::err(error),
            };
            let mut slot = self
                .embedding
                .embedder
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let Some(embedder) = slot.as_mut() else {
                return ToolOutput::err("ranking=embedding has no embedding model configured");
            };
            let endpoint = if self.embedding.local {
                format!("local endpoint {}", self.embedding.endpoint)
            } else {
                format!("remote endpoint {}", self.embedding.endpoint)
            };
            let indexed = prepared.embed(embedder.as_mut());
            drop(slot);
            return match indexed.and_then(|indexed| indexed.render(&endpoint)) {
                Ok(text) => ToolOutput::ok(text),
                Err(error) => ToolOutput::err(error),
            };
        }
        match semantic::enabled(args) {
            Ok(true) => {
                return ToolOutput::err(
                    "semantic find requires the agent's configured-model reranking integration; omit ranking (lexical) for deterministic local retrieval",
                );
            }
            Ok(false) => {}
            Err(e) => return ToolOutput::err(e),
        }
        let supplemental = match lsp_args(args) {
            Ok(v) => v,
            Err(e) => return ToolOutput::err(e),
        };
        let found = match find_result(ctx.workspace, args) {
            Ok(found) => found,
            Err(e) => return ToolOutput::err(e),
        };
        let mut text = found.text;
        if let Some(args) = supplemental {
            let metadata = self.lsp.call(ctx, &args);
            text.push_str(
                "\n[Supplementary real language-server metadata; not part of lexical ranking]\n",
            );
            // Metadata is auxiliary: a failing server must not turn the successful lexical rows into
            // an error, so the failure is stated inline and the find result stays successful.
            if metadata.is_error {
                text.push_str(
                    "[language-server metadata failed; the lexical results above are unaffected]\n",
                );
            }
            let available = MAX_OUTPUT.saturating_sub(text.len());
            let end = metadata.text.floor_char_boundary(available);
            text.push_str(&metadata.text[..end]);
            if end < metadata.text.len() {
                text.push_str("\n[language-server metadata clipped]\n");
                if let Some(store) = ctx.workspace.artifacts() {
                    match store.retain(&metadata.text) {
                        Ok(uri) => {
                            text.push_str(&format!("[complete language-server metadata: {uri}]\n"))
                        }
                        Err(e) => {
                            return ToolOutput::err(format!(
                                "retaining language-server metadata: {e:#}"
                            ));
                        }
                    }
                }
            }
        }
        ToolOutput {
            execution: Default::default(),
            data: Some(found.data),
            text,
            is_error: false,
        }
    }
}
pub fn lsp_args(args: &Value) -> Result<Option<Value>, String> {
    let Some(path) = opt_str(args, "lsp_path")? else {
        if opt_str(args, "lsp_query")?.is_some() {
            return Err("lsp_query requires lsp_path".into());
        }
        return Ok(None);
    };
    let query = opt_str(args, "lsp_query")?.unwrap_or(req_str(args, "query")?);
    if query.trim().is_empty() || query.len() > 4096 {
        return Err("language-server query must be 1..=4096 bytes and nonblank".into());
    }
    Ok(Some(
        json!({"action":"workspace_symbols", "path":path, "query":query}),
    ))
}

#[derive(Debug)]
struct Evidence {
    path: String,
    start: usize,
    end: usize,
    score: usize,
    kind: String,
    snippet: String,
    source_sha256: String,
    context: String,
    revision: Arc<Revision>,
}
#[derive(Debug)]
struct Revision {
    path: PathBuf,
    identity: cache::Identity,
    sha256: [u8; 32],
}
impl Evidence {
    fn is_current(&self) -> bool {
        fs::symlink_metadata(&self.revision.path).is_ok_and(|meta| {
            meta.is_file()
                && !meta.file_type().is_symlink()
                && cache::Identity::of(&meta) == self.revision.identity
        }) && self
            .revision
            .path
            .canonicalize()
            .is_ok_and(|path| path == self.revision.path)
    }
    fn verify_current(&self) -> bool {
        self.verified_bytes().is_some()
    }
    fn verified_bytes(&self) -> Option<Vec<u8>> {
        // Semantic rendering happens after a charged model step. Check identity
        // first, then re-read/hash once per selected file, never once per row.
        if !self.is_current() {
            return None;
        }
        let Ok(mut file) = fs::File::open(&self.revision.path) else {
            return None;
        };
        if !file
            .metadata()
            .is_ok_and(|meta| cache::Identity::of(&meta) == self.revision.identity)
        {
            return None;
        }
        let mut data = Vec::new();
        if (&mut file)
            .take(MAX_FILE + 1)
            .read_to_end(&mut data)
            .is_err()
            || data.len() as u64 > MAX_FILE
            || !file
                .metadata()
                .is_ok_and(|meta| cache::Identity::of(&meta) == self.revision.identity)
            || !self.is_current()
        {
            return None;
        }
        use sha2::{Digest, Sha256};
        let revision: [u8; 32] = Sha256::digest(&data).into();
        (revision == self.revision.sha256).then_some(data)
    }
}
struct Retrieval {
    results: Vec<Evidence>,
    limit: usize,
    exact: bool,
    coverage: String,
    /// Whether the walk covered the whole scope with nothing omitted: the only state in which an
    /// empty result proves absence.
    complete: bool,
    preview_terms: Vec<(String, usize)>,
}
pub(crate) fn tokens(text: &str) -> BTreeSet<String> {
    // Split snake_case and camelCase before lowercasing; no language-model interpretation.
    let mut separated = String::with_capacity(text.len());
    let mut lower = false;
    for c in text.chars() {
        if lower && c.is_uppercase() {
            separated.push(' ');
        }
        separated.push(c);
        lower = c.is_lowercase();
    }
    separated
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| s.len() > 1)
        .map(|s| s.to_lowercase())
        .filter(|s| {
            !matches!(
                s.as_str(),
                "the"
                    | "and"
                    | "for"
                    | "with"
                    | "from"
                    | "that"
                    | "this"
                    | "where"
                    | "how"
                    | "does"
                    | "which"
                    | "into"
                    | "are"
                    | "when"
                    | "implement"
                    | "implementation"
            )
        })
        .collect()
}
/// `tokens` with light suffix folding, so `persisted`, `persists` and `persisting` share one term.
/// Only find's own index and query use it; other callers keep exact `tokens`.
pub(crate) fn search_terms(text: &str) -> BTreeSet<String> {
    tokens(text).into_iter().map(|token| stem(&token)).collect()
}
/// Changes whenever a file's content may have changed, without reading it.
pub(in crate::tools) fn file_identity(meta: &fs::Metadata) -> String {
    format!("{:?}", cache::Identity::of(meta))
}
fn stem(word: &str) -> String {
    if !word.is_ascii() || word.len() <= 3 || word.bytes().any(|b| b.is_ascii_digit()) {
        return word.to_owned();
    }
    let mut out = word.to_owned();
    let strip_double = |out: &mut String| {
        let bytes = out.as_bytes();
        let n = bytes.len();
        if n > 3 && bytes[n - 1] == bytes[n - 2] && !matches!(bytes[n - 1], b'l' | b's' | b'z') {
            out.pop();
        }
    };
    if out.len() > 4 && out.ends_with("ies") {
        out.truncate(out.len() - 3);
        out.push('y');
    } else if out.len() > 5 && out.ends_with("ing") {
        out.truncate(out.len() - 3);
        strip_double(&mut out);
    } else if out.len() > 4 && out.ends_with("ed") {
        out.truncate(out.len() - 2);
        strip_double(&mut out);
    } else if out.ends_with('s')
        && !(out.ends_with("ss") || out.ends_with("us") || out.ends_with("is"))
    {
        out.pop();
    }
    if out.len() > 4 && out.ends_with('e') {
        out.pop();
    }
    out
}
fn quoted(query: &str) -> Result<Vec<String>, String> {
    let parts: Vec<_> = query.split('"').collect();
    if parts.len() % 2 == 0 {
        return Err("unclosed quoted phrase in behavior query".into());
    }
    Ok(parts
        .iter()
        .skip(1)
        .step_by(2)
        .filter(|p| !p.is_empty())
        .map(|p| p.to_lowercase())
        .collect())
}
pub(crate) fn declarations(path: &Path, text: &str) -> Vec<(usize, usize, String)> {
    declarations_with_byte_start(path, text)
        .into_iter()
        .map(|(start, end, kind, _)| (start, end, kind))
        .collect()
}

pub(crate) fn declarations_with_byte_start(
    path: &Path,
    text: &str,
) -> Vec<(usize, usize, String, usize)> {
    #[cfg(test)]
    tests::record_declaration_parse(path);
    let Some(lang) = SupportLang::from_path(path) else {
        return vec![];
    };
    let Ok(tree) = AstGrep::try_new(text, lang) else {
        return vec![];
    };
    tree.root()
        .dfs()
        .filter_map(|node| {
            let kind = node.kind();
            if !matches!(
                kind.as_ref(),
                "function_item"
                    | "struct_item"
                    | "enum_item"
                    | "trait_item"
                    | "impl_item"
                    | "function_definition"
                    | "class_definition"
                    | "function_declaration"
                    | "method_declaration"
                    | "class_declaration"
                    | "interface_declaration"
                    | "type_declaration"
                    | "method_definition"
                    | "arrow_function"
            ) {
                return None;
            }
            let start = node.start_pos().line() + 1;
            let end = node.end_pos().line() + 1;
            Some((start, end, format!("{lang}:{}", kind), node.range().start))
        })
        .take(4000)
        .collect()
}
/// Workspace mutation observers call this before changing a path. Cache hits
/// additionally verify a fresh read, so external writes need no observer.
pub(crate) fn invalidate(path: &Path) {
    cache::invalidate(path);
}

struct Ranked {
    evidence: Evidence,
    sequence: usize,
    lexical: Option<LexicalMatch>,
}

struct LexicalMatch {
    terms: Vec<usize>,
    header: Vec<usize>,
    filename: Vec<usize>,
    bonus: usize,
    peak_line_hits: usize,
    alias_hit: bool,
}

impl PartialEq for Ranked {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}
impl Eq for Ranked {}
impl PartialOrd for Ranked {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Ranked {
    fn cmp(&self, other: &Self) -> Ordering {
        rank(&self.evidence, &other.evidence).then(self.sequence.cmp(&other.sequence))
    }
}
/// One span offered to `retain`: its location, rank score and provenance.
struct Span<'a> {
    path: &'a str,
    start: usize,
    end: usize,
    score: usize,
    kind: &'a str,
    source_sha256: &'a str,
    revision: &'a Arc<Revision>,
}
fn retain(
    heap: &mut BinaryHeap<Ranked>,
    sequence: &mut usize,
    span: Span<'_>,
    materialize: impl FnOnce() -> (String, String, Option<LexicalMatch>),
) {
    let Span {
        path,
        start,
        end,
        score,
        kind,
        source_sha256,
        revision,
    } = span;
    let order = *sequence;
    *sequence += 1;
    if heap.len() == 1000
        && heap.peek().is_some_and(|worst| {
            // Match the stable full-source sort, including original declaration/window order.
            let hit = &worst.evidence;
            (
                order_key(hit.score, &hit.path, hit.start, hit.end),
                worst.sequence,
            ) <= (order_key(score, path, start, end), order)
        })
    {
        return;
    }
    let (snippet, context, lexical) = materialize();
    if heap.len() == 1000 {
        heap.pop();
    }
    heap.push(Ranked {
        evidence: Evidence {
            path: path.to_owned(),
            start,
            end,
            score,
            kind: kind.to_owned(),
            snippet,
            source_sha256: source_sha256.to_owned(),
            context,
            revision: Arc::clone(revision),
        },
        sequence: order,
        lexical,
    });
}
/// The ordinary overlapping windows cover individual search terms. Do not let an
/// enormous declaration pool unrelated matches that no single preview can show.
/// Keep its header searchable; a phrase or literal crossing window boundaries
/// also gets a fallback excerpt located at the match, rather than at the header.
fn lexical_declaration_focus(
    source: &cache::Source,
    start: usize,
    end: usize,
    phrases: &[String],
    keywords: &[String],
) -> (usize, usize, bool) {
    if end - start < SOURCE_LINES {
        return (start, end, false);
    }
    let folded = source.folded(start, end);
    let body = source.body(start, end);
    let matched_prefix = phrases
        .first()
        .and_then(|phrase| folded.find(phrase).map(|offset| &folded[..offset]))
        .or_else(|| {
            keywords
                .iter()
                .find_map(|word| body.find(word).map(|offset| &body[..offset]))
        });
    if let Some(prefix) = matched_prefix {
        let line = start + prefix.bytes().filter(|byte| *byte == b'\n').count();
        let first = line.saturating_sub(2).max(start);
        return (first, end.min(first + SOURCE_LINES - 1), true);
    }
    (start, start, false)
}

fn intersects(lines: &[usize], start: usize, end: usize) -> bool {
    lines
        .get(lines.partition_point(|line| *line < start))
        .is_some_and(|line| *line <= end)
}
/// Numbered source lines for an exact-text row: the matched line(s), never the span preamble.
fn snippet(lines: &[&str], start: usize, end: usize) -> String {
    (start.max(1)..=end.min(lines.len()).max(start.max(1)))
        .take(3)
        .filter_map(|line| lines.get(line - 1).map(|text| numbered(line, text)))
        .collect::<Vec<_>>()
        .join(" | ")
}
fn numbered(line: usize, text: &str) -> String {
    let text = text.trim();
    let cut = text.floor_char_boundary(160);
    if cut < text.len() {
        format!("{line}:{}…", &text[..cut])
    } else {
        format!("{line}:{text}")
    }
}
/// The lines of a ranked span that actually contain query terms (up to three, the ones matching
/// the most distinct terms), numbered and in source order. A row then shows why it matched instead
/// of the span's first lines, which are often an unrelated preamble.
fn matched_lines(
    source: &cache::Source,
    postings: &[&Vec<usize>],
    start: usize,
    end: usize,
) -> (String, usize) {
    let mut counts: BTreeMap<usize, usize> = BTreeMap::new();
    for lines in postings {
        let first = lines.partition_point(|line| *line < start);
        for &line in lines[first..].iter().take_while(|line| **line <= end) {
            *counts.entry(line).or_default() += 1;
        }
    }
    let mut best: Vec<(usize, usize)> = counts.into_iter().collect();
    best.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    let peak_line_hits = best.first().map_or(0, |&(_, hits)| hits);
    let mut chosen: Vec<usize> = best.into_iter().take(3).map(|(line, _)| line).collect();
    if chosen.is_empty() {
        // Phrase or keyword evidence without a term posting: show the span's first lines.
        chosen = (start..=end.min(start + 2)).collect();
    }
    chosen.sort_unstable();
    let snippet = chosen
        .into_iter()
        .filter(|line| *line >= 1 && *line <= source.lines())
        .map(|line| numbered(line, source.body(line, line)))
        .collect::<Vec<_>>()
        .join(" | ");
    (snippet, peak_line_hits)
}
fn query_and_limit(args: &Value) -> Result<(&str, u64), String> {
    let query = req_str(args, "query")?;
    if query.trim().is_empty() || query.len() > 4096 {
        return Err("query must be 1..=4096 bytes and nonblank".into());
    }
    let limit = opt_u64(args, "limit")?.unwrap_or(20);
    if !(1..=100).contains(&limit) {
        return Err("limit must be 1..=100".into());
    }
    Ok((query, limit))
}

fn path_find(ws: &Workspace, args: &Value) -> Result<String, String> {
    if opt_str(args, "ranking")?.is_some_and(|value| value != "lexical") {
        return Err("path mode matches names only; omit ranking or use lexical".into());
    }
    for key in ["related", "keywords", "lsp_path", "lsp_query"] {
        if !args[key].is_null() {
            return Err(format!("{key} is not used in path mode; omit it"));
        }
    }
    let (query, limit) = query_and_limit(args)?;
    let mut out = crate::tools::fs::search::find_paths(ws, args, query, limit, MAX_OUTPUT)?;
    if (out.starts_with("no matches") || out.starts_with("no matching names"))
        && query.contains(['*', '?'])
    {
        out.push_str(
            "[hint: `search` action=ranked with mode=path matches space-separated path words, not wildcards; use `search` action=paths for glob patterns]\n",
        );
    }
    Ok(out)
}

// A conservative vocabulary for breaking lexical ties, not query expansion. Only
// suggest a counterpart when the query names one side, never both.
fn behavior_aliases(terms: &BTreeSet<String>) -> Vec<(String, String)> {
    [
        ("save", "persist"),
        ("delete", "remove"),
        ("cache", "memoize"),
        ("directory", "folder"),
        ("cancel", "abort"),
        ("deserialize", "decode"),
        ("serialize", "encode"),
    ]
    .into_iter()
    .filter_map(|(a, b)| {
        let (a, b) = (stem(a), stem(b));
        match (terms.contains(&a), terms.contains(&b)) {
            (true, false) => Some((a, b)),
            (false, true) => Some((b, a)),
            _ => None,
        }
    })
    .collect()
}

fn retrieve(ws: &Workspace, args: &Value, semantic: bool) -> Result<Retrieval, String> {
    let (query, limit) = query_and_limit(args)?;
    let exact = match opt_str(args, "mode")?.unwrap_or("behavior") {
        "exact" => true,
        "behavior" => false,
        _ => return Err("mode must be behavior or exact".into()),
    };
    let terms = search_terms(query);
    let lexical = !exact && !semantic;
    let mut document_frequency = vec![0usize; terms.len()];
    let phrases = if exact { vec![] } else { quoted(query)? };
    let keywords: Vec<String> = match args.get("keywords") {
        None | Some(Value::Null) => vec![],
        Some(Value::Array(items)) if items.len() <= 32 => items
            .iter()
            .map(|v| {
                v.as_str()
                    .filter(|s| !s.is_empty() && s.len() <= 256)
                    .map(str::to_owned)
                    .ok_or("keywords must contain nonempty strings up to 256 bytes".to_string())
            })
            .collect::<Result<_, _>>()?,
        _ => return Err("keywords must be an array of at most 32 strings".into()),
    };
    if !semantic && !exact && terms.is_empty() && phrases.is_empty() && keywords.is_empty() {
        return Err("behavior query contains no searchable terms".into());
    }
    let aliases = if lexical && terms.len() > 1 && phrases.is_empty() && keywords.is_empty() {
        behavior_aliases(&terms)
    } else {
        Vec::new()
    };
    let start = ws.resolve_read(opt_str(args, "path")?.unwrap_or("."))?;
    if !start.exists() {
        return Err("search scope does not exist".into());
    }
    cache::prune(ws.root());
    // Unscoped behavior searches visit source before recognized build output, so generated output
    // cannot exhaust the budget first. Explicit scopes and exact mode keep the plain walk order.
    let unscoped = opt_str(args, "path")?.is_none();
    let mut walk = if !exact && unscoped {
        Walk::new(ws).source_first()
    } else {
        Walk::new(ws)
    };
    let (mut bytes, mut skipped, mut scanned) = (0u64, 0usize, 0usize);
    let mut byte_capped = false;
    let mut heap = BinaryHeap::new();
    let mut sequence = 0usize;
    let workers = std::thread::available_parallelism()
        .map(std::num::NonZeroUsize::get)
        .unwrap_or(1)
        .min(MAX_FIND_WORKERS);

    enum PreparedFile {
        Invalid,
        Binary {
            len: u64,
        },
        ByteCap {
            len: u64,
        },
        Exact {
            rel: String,
            text: String,
            len: u64,
            source_sha256: String,
            revision: Arc<Revision>,
        },
        Indexed {
            rel: String,
            len: u64,
            source_sha256: String,
            revision: Arc<Revision>,
            term_hits: Vec<bool>,
            source: Option<Arc<cache::Source>>,
            text_for_syntax: Option<String>,
        },
    }

    let prepare_one = |path: &Path, remaining_bytes: u64| -> PreparedFile {
        // Cache entries never enumerate files or bypass the current scope/ignore policy.
        let Ok(meta) = fs::symlink_metadata(path) else {
            return PreparedFile::Invalid;
        };
        if !meta.is_file() || meta.file_type().is_symlink() || meta.len() > MAX_FILE {
            return PreparedFile::Invalid;
        }
        if meta.len() > remaining_bytes {
            return PreparedFile::ByteCap { len: meta.len() };
        }
        let identity = cache::Identity::of(&meta);
        let Ok(mut file) = crate::tools::fs::walk::open_search_file(path) else {
            return PreparedFile::Invalid;
        };
        let mut data = Vec::with_capacity(meta.len() as usize);
        let rel = ws.rel(path);
        // Validate both the open descriptor and its path: replacement, same-size
        // overwrite, deletion and symlink races cannot reuse old evidence.
        let stable = file
            .metadata()
            .is_ok_and(|meta| cache::Identity::of(&meta) == identity)
            && (&mut file)
                .take(MAX_FILE + 1)
                .read_to_end(&mut data)
                .is_ok()
            && data.len() as u64 <= MAX_FILE
            && data.len() as u64 == meta.len()
            && file
                .metadata()
                .is_ok_and(|meta| cache::Identity::of(&meta) == identity)
            && fs::symlink_metadata(path).is_ok_and(|meta| {
                !meta.file_type().is_symlink() && cache::Identity::of(&meta) == identity
            })
            && ws.resolve_read(&rel).is_ok_and(|resolved| resolved == path);
        if !stable {
            return PreparedFile::Invalid;
        }
        let len = data.len() as u64;
        if len > remaining_bytes {
            return PreparedFile::ByteCap { len };
        }
        let Ok(text) = String::from_utf8(data) else {
            return PreparedFile::Binary { len };
        };
        if text.contains('\0') {
            return PreparedFile::Binary { len };
        }
        use sha2::{Digest, Sha256};
        let digest = Sha256::digest(text.as_bytes());
        let source_sha256 = dial_core::hex(&digest);
        let revision = Arc::new(Revision {
            path: path.to_path_buf(),
            identity: identity.clone(),
            sha256: digest.into(),
        });
        if exact {
            return PreparedFile::Exact {
                rel,
                text,
                len,
                source_sha256,
                revision,
            };
        }
        let source = cache::load_or_index(ws.root(), path, &rel, &identity, digest.into(), &text);
        let term_hits = if lexical {
            terms
                .iter()
                .map(|term| source.postings.contains_key(term))
                .collect()
        } else {
            Vec::new()
        };
        // A necessary condition for a span to match, using the same normalized
        // text/postings as scoring. Keep broad semantic candidates unchanged.
        let accepted = semantic
            || source.lines() > 0
                && phrases
                    .iter()
                    .all(|phrase| source.folded(1, source.lines()).contains(phrase))
                && (!phrases.is_empty()
                    || terms.iter().any(|term| source.postings.contains_key(term))
                    || keywords
                        .iter()
                        .any(|keyword| source.body(1, source.lines()).contains(keyword)));
        let (source, text_for_syntax) = if accepted {
            let needs_syntax = !source.syntax_indexed();
            (Some(source), needs_syntax.then_some(text))
        } else {
            (None, None)
        };
        PreparedFile::Indexed {
            rel,
            len,
            source_sha256,
            revision,
            term_hits,
            source,
            text_for_syntax,
        }
    };

    let mut absorb_batch = |batch: &mut Vec<PathBuf>| -> bool {
        let paths = std::mem::take(batch);
        if paths.is_empty() {
            return true;
        }
        let remaining_bytes = MAX_TOTAL.saturating_sub(bytes);
        let prepared: Vec<PreparedFile> = if workers < 2 || paths.len() < FIND_PARALLEL_MIN_FILES {
            paths
                .iter()
                .map(|path| prepare_one(path, remaining_bytes))
                .collect()
        } else {
            use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};
            let next = AtomicUsize::new(0);
            let active = workers.min(paths.len());
            let mut slots: Vec<Option<PreparedFile>> = (0..paths.len()).map(|_| None).collect();
            let results: Vec<Vec<(usize, PreparedFile)>> = std::thread::scope(|scope| {
                let mut handles = Vec::with_capacity(active);
                for _ in 0..active {
                    let next = &next;
                    let paths = &paths;
                    let prepare_one = &prepare_one;
                    handles.push(scope.spawn(move || {
                        let mut local = Vec::new();
                        loop {
                            let idx = next.fetch_add(1, AtomicOrdering::Relaxed);
                            if idx >= paths.len() {
                                break;
                            }
                            local.push((idx, prepare_one(&paths[idx], remaining_bytes)));
                        }
                        local
                    }));
                }
                handles
                    .into_iter()
                    .map(|handle| handle.join().expect("find worker panicked"))
                    .collect()
            });
            for local in results {
                for (idx, item) in local {
                    slots[idx] = Some(item);
                }
            }
            slots
                .into_iter()
                .map(|slot| slot.expect("every find batch item must produce a result"))
                .collect()
        };

        for (path, item) in paths.iter().zip(prepared) {
            match item {
                PreparedFile::Invalid => {
                    invalidate(path);
                    skipped += 1;
                }
                PreparedFile::Binary { len } => {
                    if bytes + len > MAX_TOTAL {
                        byte_capped = true;
                        return false;
                    }
                    bytes += len;
                    invalidate(path);
                    skipped += 1;
                }
                PreparedFile::ByteCap { len } => {
                    if bytes + len > MAX_TOTAL {
                        byte_capped = true;
                        return false;
                    }
                    // Rare race where remaining_bytes changed; should not happen since
                    // bytes only increases within a batch.
                    byte_capped = true;
                    return false;
                }
                PreparedFile::Exact {
                    rel,
                    text,
                    len,
                    source_sha256,
                    revision,
                } => {
                    if bytes + len > MAX_TOTAL {
                        byte_capped = true;
                        return false;
                    }
                    bytes += len;
                    scanned += 1;
                    let lines: Vec<_> = text.lines().collect();
                    let (mut previous_offset, mut line) = (0, 1);
                    for (offset, matched) in text.match_indices(query).take(100) {
                        line += text[previous_offset..offset]
                            .bytes()
                            .filter(|b| *b == b'\n')
                            .count();
                        previous_offset = offset;
                        let end = line + matched.bytes().filter(|b| *b == b'\n').count();
                        retain(
                            &mut heap,
                            &mut sequence,
                            Span {
                                path: &rel,
                                start: line,
                                end,
                                score: 1,
                                kind: "exact-text",
                                source_sha256: &source_sha256,
                                revision: &revision,
                            },
                            || (snippet(&lines, line, end), String::new(), None),
                        );
                    }
                }
                PreparedFile::Indexed {
                    rel,
                    len,
                    source_sha256,
                    revision,
                    term_hits,
                    source,
                    text_for_syntax,
                } => {
                    if bytes + len > MAX_TOTAL {
                        byte_capped = true;
                        return false;
                    }
                    bytes += len;
                    scanned += 1;
                    if lexical {
                        for (hit, count) in term_hits.into_iter().zip(&mut document_frequency) {
                            *count += usize::from(hit);
                        }
                    }
                    let Some(source) = source else {
                        continue;
                    };
                    let source = if let Some(text) = text_for_syntax {
                        cache::with_declarations(
                            ws.root(),
                            path,
                            &revision.identity,
                            revision.sha256,
                            &text,
                            source,
                        )
                    } else {
                        source
                    };
                    // Lexical retrieval retains its original global top 1000. Semantic
                    // retrieval first ranks a bounded file-local pool, then contributes
                    // at most four nonoverlapping spans to the bounded global pool.
                    let mut file_heap = BinaryHeap::new();
                    let target = if semantic { &mut file_heap } else { &mut heap };
                    // Query tokens are compiled once; resolve their per-file postings once.
                    // A range query is equivalent to tokens(joined full-source lines), without
                    // copying, lowercasing or tokenizing each overlapping declaration/window.
                    let postings: Vec<_> = terms
                        .iter()
                        .filter_map(|term| source.postings.get(term))
                        .collect();
                    let alias_postings: Vec<_> = aliases
                        .iter()
                        .filter_map(|(term, alias)| {
                            Some((source.postings.get(term), source.postings.get(alias)?))
                        })
                        .collect();
                    let path_score = terms.intersection(&source.path_terms).count() * 3;
                    let filename_terms = if lexical {
                        path.file_stem()
                            .and_then(|name| name.to_str())
                            .map_or_else(BTreeSet::new, search_terms)
                    } else {
                        BTreeSet::new()
                    };
                    let filename: Vec<_> = terms
                        .iter()
                        .enumerate()
                        .filter_map(|(i, term)| filename_terms.contains(term).then_some(i))
                        .collect();
                    let windows = (1..=source.lines())
                        .step_by(8)
                        .map(|line| (line, (line + 15).min(source.lines()), "lexical-window"));
                    let spans = source
                        .declarations
                        .iter()
                        .map(|(start, end, kind)| (*start, *end, kind.as_str()))
                        .chain(windows);
                    for (start, end, kind) in spans {
                        if start == 0 || start > source.lines() {
                            continue;
                        }
                        let declaration_end = end.min(source.lines());
                        if !phrases
                            .iter()
                            .all(|phrase| source.folded(start, declaration_end).contains(phrase))
                        {
                            continue;
                        }
                        let (start, end, fallback) = if semantic || kind == "lexical-window" {
                            (start, declaration_end, false)
                        } else {
                            lexical_declaration_focus(
                                &source,
                                start,
                                declaration_end,
                                &phrases,
                                &keywords,
                            )
                        };
                        let body = source.body(start, end);
                        let hits = postings
                            .iter()
                            .filter(|lines| intersects(lines, start, end))
                            .count();
                        let literal_hits = keywords
                            .iter()
                            .filter(|keyword| body.contains(keyword.as_str()))
                            .count();
                        if hits == 0
                            && literal_hits == 0
                            && phrases.is_empty()
                            && !semantic
                            && !fallback
                        {
                            continue;
                        }
                        let title_hits = postings
                            .iter()
                            .filter(|lines| intersects(lines, start, start))
                            .count();
                        let score = hits * 10
                            + title_hits * 8
                            + path_score
                            + literal_hits * 15
                            + phrases.len() * 20
                            + usize::from(kind != "lexical-window") * 2;
                        // A fallback may establish a phrase match only in the enclosing
                        // scope. Prefer every self-contained method or window over it.
                        let (score, kind) = if fallback {
                            (1, "declaration-match-window")
                        } else {
                            (score, kind)
                        };
                        // A match on a large declaration's header is scored on the header
                        // alone, but still supplies the usual bounded source preview.
                        let end = if end == start && declaration_end > end {
                            declaration_end.min(start + SOURCE_LINES - 1)
                        } else {
                            end
                        };
                        retain(
                            target,
                            &mut sequence,
                            Span {
                                path: &rel,
                                start,
                                end,
                                score,
                                kind,
                                source_sha256: &source_sha256,
                                revision: &revision,
                            },
                            || {
                                let (snippet, peak_line_hits) =
                                    matched_lines(&source, &postings, start, end);
                                let context = if semantic {
                                    body.chars().take(2400).collect()
                                } else {
                                    String::new()
                                };
                                let lexical_match = (lexical && !fallback).then(|| {
                                    let mut matched = Vec::new();
                                    let mut header = Vec::new();
                                    for (i, term) in terms.iter().enumerate() {
                                        if let Some(lines) = source.postings.get(term) {
                                            if intersects(lines, start, end.min(declaration_end)) {
                                                matched.push(i);
                                            }
                                            if kind != "lexical-window"
                                                && intersects(lines, start, start)
                                            {
                                                header.push(i);
                                            }
                                        }
                                    }
                                    LexicalMatch {
                                        terms: matched,
                                        header,
                                        filename: filename.clone(),
                                        peak_line_hits,
                                        alias_hit: alias_postings.iter().any(|(term, alias)| {
                                            intersects(alias, start, end)
                                                && !term.is_some_and(|lines| {
                                                    intersects(lines, start, end)
                                                })
                                        }),
                                        bonus: literal_hits * 15
                                            + phrases.len() * 20
                                            + usize::from(kind != "lexical-window") * 2,
                                    }
                                });
                                (snippet, context, lexical_match)
                            },
                        );
                    }
                    if semantic {
                        let mut selected: Vec<Ranked> = Vec::new();
                        for hit in file_heap.into_sorted_vec() {
                            if semantic::can_add_candidate(
                                selected.iter().map(|hit| &hit.evidence),
                                &hit.evidence,
                            ) {
                                selected.push(hit);
                            }
                            if selected.len() == semantic::MAX_PER_PATH {
                                break;
                            }
                        }
                        for hit in selected {
                            heap.push(hit);
                            if heap.len() > 1000 {
                                heap.pop();
                            }
                        }
                    }
                }
            }
        }
        true
    };

    let mut batch: Vec<PathBuf> = Vec::with_capacity(FIND_PARALLEL_BATCH);
    let mut stopped = false;
    walk.run(&start, &mut |path| {
        batch.push(path.to_path_buf());
        if batch.len() >= FIND_PARALLEL_BATCH && !absorb_batch(&mut batch) {
            stopped = true;
            return false;
        }
        true
    });
    if !stopped {
        absorb_batch(&mut batch);
    }
    let mut current = BTreeMap::new();
    let mut stale = 0usize;
    let saturated = heap.len() >= 1000;
    let mut ranked = heap.into_sorted_vec();
    let mut preview_terms = Vec::new();
    if lexical {
        // Rerank the bounded shortlist with smoothed inverse document frequency.
        // Count scanned files containing a term, not repetitions within a file.
        let weights: Vec<_> = document_frequency
            .into_iter()
            .map(|df| (10.0 * (1.0 + scanned as f64 / (df + 1) as f64).ln()).round() as usize)
            .collect();
        let weighted = |indices: &[usize]| indices.iter().map(|&i| weights[i]).sum::<usize>();
        let intent = SearchIntent::of(&terms);
        for hit in &mut ranked {
            if let Some(evidence) = &hit.lexical {
                let raw = weighted(&evidence.terms)
                    + weighted(&evidence.header) / 3
                    + weighted(&evidence.filename)
                    + evidence.bonus;
                hit.evidence.score = intent.adjust(&hit.evidence.path, raw);
            }
        }
        ranked.sort_unstable();
        // For identical direct coverage and corpus-weighted score, prefer terms
        // occurring together over incidental matches scattered across a span.
        // Reuse snippet counts; keep aliases secondary and constrained queries intact.
        if terms.len() > 1 && phrases.is_empty() && keywords.is_empty() {
            for tied in ranked.chunk_by_mut(|a, b| {
                a.evidence.score == b.evidence.score
                    && matches!((&a.lexical, &b.lexical), (Some(x), Some(y)) if x.terms == y.terms)
            }) {
                tied.sort_by_key(|hit| {
                    std::cmp::Reverse(
                        hit.lexical
                            .as_ref()
                            .map(|m| (m.peak_line_hits, m.alias_hit)),
                    )
                });
            }
        }
        // Do not override explicitly requested phrases or keyword evidence.
        if phrases.is_empty() && keywords.is_empty() {
            preview_terms = terms.into_iter().zip(weights).collect();
        }
    }
    let results = ranked
        .into_iter()
        .map(|hit| hit.evidence)
        .filter(|hit| {
            let valid = if let Some(valid) = current.get(&hit.revision.path) {
                *valid
            } else {
                let valid = hit.is_current();
                current.insert(hit.revision.path.clone(), valid);
                valid
            };
            if !valid {
                invalidate(&hit.revision.path);
                stale += 1;
            }
            valid
        })
        .collect();
    let coverage = format!(
        "[{scanned} UTF-8 files scanned; {skipped} binary/oversize/unreadable/changing files skipped; {bytes} bytes; walk truncated={}; corpus byte cap={byte_capped}; corpus limit=64 MiB (fresh read bytes, including cache reuse); file limit=2 MiB; at most 100 exact hits/file and 1000 candidates retained; {stale} stale candidates omitted at return; immutable evidence cache=32 MiB decoded/128 files, source SHA256 verified at every read boundary]\n",
        walk.truncated
    );
    Ok(Retrieval {
        results,
        preview_terms,
        limit: limit as usize,
        exact,
        coverage,
        // Conservative: any skipped (binary, oversize, unreadable, changing) file is incomplete.
        complete: !walk.truncated && !byte_capped && skipped == 0 && stale == 0 && !saturated,
    })
}

/// What kind of file a behavior query is after. Agents searching by behavior almost always want
/// the implementing code, so prose (changelogs, docs, READMEs) and tests rank below source unless
/// the query itself asks for them. Only the final lexical score changes; nothing is filtered out.
struct SearchIntent {
    prose: bool,
    tests: bool,
}
impl SearchIntent {
    fn of(terms: &BTreeSet<String>) -> Self {
        let any = |words: &[&str]| words.iter().any(|word| terms.contains(*word));
        Self {
            prose: any(&[
                "doc",
                "readm",
                "changelog",
                "guid",
                "markdown",
                "documentation",
                "releas",
                "note",
            ]),
            tests: any(&["test", "spec", "fixtur"]),
        }
    }
    fn adjust(&self, path: &str, score: usize) -> usize {
        if !self.prose && prose_path(path) {
            score / 3
        } else if !self.tests && crate::tools::fs::search::conventional_test(Path::new(path)) {
            score * 2 / 3
        } else {
            score
        }
    }
}
fn prose_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    let name = lower.rsplit('/').next().unwrap_or(&lower);
    [".md", ".mdx", ".markdown", ".rst", ".txt", ".adoc"]
        .iter()
        .any(|ext| name.ends_with(ext))
        || name.starts_with("changelog")
        || lower
            .split('/')
            .any(|part| matches!(part, "docs" | "doc" | "documentation"))
}
/// Lexical find rows plus structured facts about those same rows. The text stays the model-facing
/// result; `data` lets the controller count evidence and absence without parsing prose.
struct Found {
    text: String,
    data: Value,
}

#[cfg(test)]
pub(in crate::tools) fn find(ws: &Workspace, args: &Value) -> Result<String, String> {
    find_result(ws, args).map(|found| found.text)
}

fn find_result(ws: &Workspace, args: &Value) -> Result<Found, String> {
    let retrieved = retrieve(ws, args, false)?;
    let mut out = String::from(if retrieved.exact {
        "Exact-text matches; each row shows its numbered matching lines.\n"
    } else {
        "Ranked matches (word stems + syntax declarations; docs/tests rank below source unless asked for). Each row shows the numbered lines that matched; the source excerpts below are complete reads.\n"
    });
    let mut chosen: Vec<(&str, usize, usize, &str)> = vec![];
    let mut shown = vec![];
    let mut summaries = Vec::new();
    let mut full_bytes = out.len();
    let mut compact_bytes = out.len();
    // Budget the footer as well as the numbered source. Use the largest possible result count.
    let summary_budget = MAX_OUTPUT.saturating_sub(
        FIND_SOURCE_RESERVE
            + retrieved.coverage.len()
            + format!("[{} results]\n", retrieved.limit).len(),
    );
    let mut hits: Vec<_> = retrieved.results.iter().collect();
    if !retrieved.exact {
        // Keep the strongest span for each path ahead of additional spans so a
        // broad query can show more files within the same row and byte budgets.
        let mut paths = BTreeSet::new();
        let mut additional = Vec::new();
        hits.retain(|&hit| {
            if paths.insert(hit.path.as_str()) {
                true
            } else {
                additional.push(hit);
                false
            }
        });
        hits.extend(additional);
    }
    // A hit left out for the row limit or the output cap makes the result partial, never absent.
    let mut capped = false;
    for hit in hits {
        if chosen.len() >= retrieved.limit {
            capped = true;
            break;
        }
        // Merge spans that overlap or nearly touch an earlier row of the same file, and keep at
        // most three rows per file so one large file cannot crowd out the rest.
        if !retrieved.exact {
            let same_file = chosen.iter().filter(|(p, ..)| *p == hit.path);
            let (mut rows, mut near) = (0, false);
            for (_, s, e, _) in same_file {
                rows += 1;
                near |= *s <= hit.end + NEAR_LINES && hit.start <= *e + NEAR_LINES;
            }
            if near || rows >= MAX_ROWS_PER_FILE {
                continue;
            }
        }
        let prefix = format!(
            "{}:{}-{} score={} [{}] ",
            hit.path, hit.start, hit.end, hit.score, hit.kind,
        );
        let compact_len = prefix.len() + 1; // newline
        let full_len = compact_len + hit.snippet.len();
        if full_bytes + full_len > MAX_OUTPUT
            || (!retrieved.exact && compact_bytes + compact_len > summary_budget)
        {
            capped = true;
            break;
        }
        full_bytes += full_len;
        compact_bytes += compact_len;
        summaries.push((prefix, hit.snippet.as_str()));
        chosen.push((&hit.path, hit.start, hit.end, &hit.source_sha256));
        shown.push(json!({
            "path": hit.path,
            "start": hit.start,
            "end": hit.end,
            "source_sha256": hit.source_sha256,
        }));
    }
    // Keep the ranked rows selected above. Spend only optional snippet bytes on
    // the rest of the existing fresh-source budget.
    let summary_budget = if retrieved.exact {
        summary_budget
    } else {
        summary_budget.saturating_sub(SOURCE_BYTES - FIND_SOURCE_RESERVE)
    };
    let compact = !retrieved.exact && full_bytes > summary_budget;
    let mut snippet_budget = summary_budget.saturating_sub(compact_bytes);
    let count = summaries.len();
    for (i, (prefix, snippet)) in summaries.into_iter().enumerate() {
        // Shorten optional summaries before dropping any file rows. Unused space from
        // shorter snippets is available to later rows; never split a UTF-8 character.
        let end = if compact {
            let end =
                snippet.floor_char_boundary((snippet_budget / (count - i)).min(snippet.len()));
            snippet_budget -= end;
            end
        } else {
            snippet.len()
        };
        out.push_str(&prefix);
        out.push_str(&snippet[..end]);
        out.push('\n');
    }
    if chosen.is_empty() {
        out.push_str("No matching evidence.\n");
    }
    let targets: Vec<(&str, usize, usize, &str)> = chosen.clone();
    out.push_str(&format!(
        "[{} results]\n{}",
        chosen.len(),
        retrieved.coverage
    ));
    if !retrieved.exact {
        let room = MAX_OUTPUT.saturating_sub(out.len() + SOURCE_BYTES);
        out.push_str(&indexed_declarations(ws, args, room.min(SYMBOL_BYTES)));
    }
    let related = related_section(
        ws,
        args,
        retrieved.exact,
        &targets,
        MAX_OUTPUT.saturating_sub(out.len() + SOURCE_BYTES),
    )?;
    // Discovered test/config previews get the existing sequential read policy.
    // Their context can depend on rows beyond the first share of the budget.
    let distribute = !retrieved.exact && related.previews.is_empty();
    let allows_spare = allows_fourth_source(args);
    let (source_bytes, source_files) = append_sections_with_previews(
        ws,
        &mut out,
        &targets,
        related,
        distribute,
        distribute && allows_spare,
        |path, start, end| {
            if distribute
                && !retrieved.preview_terms.is_empty()
                && let Some(hit) = retrieved
                    .results
                    .iter()
                    .find(|hit| hit.path == path && hit.start == start && hit.end == end)
                && let Some(focus) = lexical_preview(ws, hit, &retrieved.preview_terms)
            {
                return focus;
            }
            (start, end)
        },
    );
    if !retrieved.exact && allows_spare && source_files < SOURCE_FILES_WITH_SPARE {
        append_vue_spare(ws, &mut out, &targets, source_bytes);
    }
    let scope = ws.rel(&ws.resolve_read(opt_str(args, "path")?.unwrap_or("."))?);
    let data = json!({"find": {
        "mode": if retrieved.exact { "exact" } else { "lexical" },
        "scope": scope,
        // Walk truncation, byte caps, skipped or stale files and a saturated candidate pool all
        // make this partial: only a complete walk can prove that nothing matches.
        "complete": retrieved.complete && !capped,
        "capped": capped,
        "shown": shown,
    }});
    Ok(Found { text: out, data })
}

/// Reuse the ranking tokenizer and its verified file-local postings, but choose the
/// preview by nearby term coverage rather than by the full ranking span.
fn lexical_preview(
    ws: &Workspace,
    hit: &Evidence,
    terms: &[(String, usize)],
) -> Option<(usize, usize)> {
    let bytes = hit.verified_bytes()?;
    let source = cache::evidence(
        ws.root(),
        &hit.revision.path,
        &hit.path,
        &hit.revision.identity,
        hit.revision.sha256,
        std::str::from_utf8(&bytes).ok()?,
        |_| true,
    )?;
    let postings: Vec<_> = terms
        .iter()
        .filter_map(|(term, weight)| source.postings.get(term).map(|lines| (lines, *weight)))
        .collect();
    let anchors: BTreeSet<_> = postings
        .iter()
        .flat_map(|(lines, _)| lines.iter().copied())
        .collect();
    let anchor = anchors.into_iter().max_by_key(|&line| {
        let score: usize = postings
            .iter()
            .map(|(hits, weight)| {
                let i = hits.partition_point(|&n| n < line);
                let distance = hits.get(i).map_or(usize::MAX, |&n| n - line).min(if i > 0 {
                    line - hits[i - 1]
                } else {
                    usize::MAX
                });
                weight
                    * match distance {
                        0 => 4,
                        1..=2 => 2,
                        3..=5 => 1,
                        _ => 0,
                    }
            })
            .sum();
        (
            score,
            std::cmp::Reverse(line.abs_diff(hit.start)),
            std::cmp::Reverse(line),
        )
    })?;
    let start = anchor.saturating_sub(2).max(1);
    Some((start, (start + SOURCE_LINES - 1).min(source.lines())))
}

const SOURCE_SECTION: &str = "\nSource excerpts (fresh reads that count as read: do not read these rows again; only complete numbered rows are edit witnesses):\n";
const SOURCE_FILES: usize = 3;
const SOURCE_FILES_WITH_SPARE: usize = SOURCE_FILES + 1;
const SOURCE_BYTES: usize = 6 * 1024;
/// Symbol-index rows added to a ranked search, and the bytes they may take.
const MAX_SYMBOLS: usize = 6;
const SYMBOL_BYTES: usize = 2048;
const FIND_SOURCE_RESERVE: usize = 3 * 1024;
const SOURCE_LINES: usize = 40;

/// Fuse navigation with the next bounded read, using the ordinary reader's confinement,
/// formatting, truncation and witness recording. Never grant authority from ranked snippets.
pub(in crate::tools) fn source_section(
    ws: &Workspace,
    hits: &[(&str, usize, usize, &str)],
    budget: usize,
) -> String {
    render_source_section(ws, hits, budget, false, false, |_, start, end| (start, end)).0
}

/// Screen and witness the selected hit and surrounding rows within the same source revision.
pub(in crate::tools) fn focused_source_section(
    ws: &Workspace,
    (path, snapshot, line): (&Path, &str, usize),
    (start, end): (usize, usize),
    budget: usize,
) -> Option<String> {
    let rel = ws.rel(path);
    if !safe_source_path(&rel) || SupportLang::from_path(path).is_none() {
        return None;
    }
    let share = bounded_source_share(&rel, budget.checked_sub(SOURCE_SECTION.len() + 1)?)?;
    let text = crate::tools::edit::hashline::read_focused_navigation(
        ws,
        &rel,
        (path, snapshot, line),
        start,
        end - start + 1,
        share,
    )
    .ok()?;
    Some(format!("{SOURCE_SECTION}{text}\n"))
}

pub(super) fn safe_source_path(path: &str) -> bool {
    path.len() <= 256
        && !path
            .chars()
            .any(|ch| ch.is_control() || matches!(ch, '\\' | '"'))
        && !related::sensitive_path(path)
}

fn vue_source(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("vue"))
        && SupportLang::from_path(path).is_none()
}

// Leave room for the source header and optional continuation path. Use the same
// bound for the fair main renderer and the append-only Vue fallback.
fn bounded_source_share(path: &str, share: usize) -> Option<usize> {
    let overhead = 2 * path.len() + 256;
    if share < overhead + 128 {
        return None;
    }
    if crate::tools::fs::select::row_budget(share) > share - overhead {
        Some(share - overhead + 128)
    } else {
        Some(share)
    }
}

fn append_vue_spare(
    ws: &Workspace,
    out: &mut String,
    hits: &[(&str, usize, usize, &str)],
    source_bytes: usize,
) {
    let budget = SOURCE_BYTES
        .saturating_sub(source_bytes)
        .min(MAX_OUTPUT.saturating_sub(out.len()));
    if budget < 1024 {
        return;
    }
    let mut ranked = BTreeSet::new();
    let Some(&(path, start, _, _)) = hits
        .iter()
        .filter(|&&(path, _, _, _)| ranked.insert(path))
        .take(SOURCE_FILES)
        .find(|&&(path, _, _, _)| vue_source(Path::new(path)))
    else {
        return;
    };
    if !safe_source_path(path)
        || !ws
            .resolve_read(path)
            .is_ok_and(|resolved| vue_source(&resolved) && safe_source_path(&ws.rel(&resolved)))
    {
        return;
    }
    let header = if source_bytes == 0 {
        SOURCE_SECTION
    } else {
        ""
    };
    let Some(share) = bounded_source_share(path, budget.saturating_sub(header.len() + 1)) else {
        return;
    };
    if let Ok(text) =
        crate::tools::edit::hashline::read_navigation(ws, path, start, SOURCE_LINES, share)
    {
        out.push_str(header);
        out.push_str(&text);
        out.push('\n');
    }
}

fn render_source_section(
    ws: &Workspace,
    hits: &[(&str, usize, usize, &str)],
    budget: usize,
    fair: bool,
    spare: bool,
    focus: impl Fn(&str, usize, usize) -> (usize, usize),
) -> (String, usize) {
    let mut out = String::new();
    let mut files = 0;
    let budget = budget.min(SOURCE_BYTES);
    let mut visited = BTreeSet::new();
    // Documents, notebooks and resource schemes have different rendering/approval
    // contracts. Only local code files found by the confined lexical walk qualify.
    let candidates: Vec<_> = hits
        .iter()
        .copied()
        .filter(|&(path, _, _, _)| {
            safe_source_path(path)
                && SupportLang::from_path(Path::new(path)).is_some()
                && visited.insert(path)
        })
        .take(if spare {
            SOURCE_FILES_WITH_SPARE
        } else {
            SOURCE_FILES
        })
        .collect();
    // Allocate the usual three windows without considering the extra candidate.
    // Its reader receives only bytes those windows actually left unused.
    let primary_len = candidates.len().min(SOURCE_FILES);
    for (i, &(path, start, end, _)) in candidates.iter().enumerate() {
        let extra = i == SOURCE_FILES;
        if (!fair || extra) && budget.saturating_sub(out.len()) < 1024 {
            break;
        }
        let header = if out.is_empty() { SOURCE_SECTION } else { "" };
        let header = if fair {
            header
        } else {
            // Preserve the ordinary reader's eager section marker for other modes.
            out.push_str(header);
            ""
        };
        let bytes = budget.saturating_sub(out.len() + header.len());
        let share = if fair && !extra {
            if i == 0 && primary_len == SOURCE_FILES {
                bytes / 2
            } else {
                bytes / (primary_len - i)
            }
        } else {
            bytes
        };
        let share = share.saturating_sub(1);
        let share = if fair {
            let Some(share) = bounded_source_share(path, share) else {
                continue;
            };
            share
        } else {
            share
        };
        let (start, end) = if i == 0 && candidates.len() > 1 {
            // Keep the ranked start but let the bounded read fill its share with context.
            (start, if fair { start + SOURCE_LINES - 1 } else { end })
        } else {
            focus(path, start, end)
        };
        if let Ok(text) = crate::tools::edit::hashline::read_navigation(
            ws,
            path,
            start,
            (end - start + 1).min(SOURCE_LINES),
            share,
        ) {
            // The reader budgets before publishing witnesses. Always return its entire result;
            // clipping here would incorrectly authorize rows the model never received.
            out.push_str(header);
            out.push_str(&text);
            out.push('\n');
            files += 1;
        }
    }
    (out, files)
}

/// Allocate the existing read budget to the top hit, then discovered test/config candidates,
/// then remaining hits. Ranking and summary provenance are independent of this read order.
fn append_sections(
    ws: &Workspace,
    out: &mut String,
    hits: &[(&str, usize, usize, &str)],
    related: related::Bundle,
) {
    append_sections_with_previews(ws, out, hits, related, false, false, |_, start, end| {
        (start, end)
    });
}

fn append_sections_with_previews(
    ws: &Workspace,
    out: &mut String,
    hits: &[(&str, usize, usize, &str)],
    related: related::Bundle,
    fair: bool,
    spare: bool,
    focus: impl Fn(&str, usize, usize) -> (usize, usize),
) -> (usize, usize) {
    out.push_str(&related.text);
    let mut previews = Vec::new();
    previews.extend(hits.first().copied());
    previews.extend(related.previews.iter().map(|target| {
        (
            target.path.as_str(),
            target.start,
            target.end,
            target.sha256.as_str(),
        )
    }));
    previews.extend(hits.iter().skip(1).copied());
    let (source, files) = render_source_section(
        ws,
        &previews,
        MAX_OUTPUT.saturating_sub(out.len()),
        fair,
        spare,
        focus,
    );
    out.push_str(&source);
    (source.len(), files)
}

/// Source-excerpt files in an authentic retained find result, bounded to the original search
/// scope. The hashline rehydrator still verifies the raw digest, tag and every numbered row.
pub(crate) fn source_targets(ws: &Workspace, args: &Value, text: &str) -> Vec<String> {
    if args["mode"] == "path" {
        return Vec::new(); // Names are never source evidence, including on resume.
    }
    let Ok(scope) = ws.resolve_read(args["path"].as_str().unwrap_or(".")) else {
        return Vec::new();
    };
    let allows_spare = allows_fourth_source(args);
    let limit = if allows_spare {
        SOURCE_FILES_WITH_SPARE
    } else {
        SOURCE_FILES
    };
    source_paths_with_limit(ws, text, limit, allows_spare)
        .into_iter()
        .filter(|path| {
            ws.resolve_read(path)
                .is_ok_and(|path| path.starts_with(&scope))
        })
        .collect()
}

/// Confined local code paths named by the shared source-excerpt renderer.
/// Callers must additionally enforce their own original discovery scope.
pub(in crate::tools) fn source_paths(ws: &Workspace, text: &str) -> Vec<String> {
    source_paths_with_limit(ws, text, SOURCE_FILES, false)
}

fn allows_fourth_source(args: &Value) -> bool {
    matches!(args["mode"].as_str(), None | Some("behavior"))
        && matches!(args["ranking"].as_str(), None | Some("lexical"))
        && args["lsp_path"].is_null()
}

fn source_paths_with_limit(
    ws: &Workspace,
    text: &str,
    limit: usize,
    allow_vue: bool,
) -> Vec<String> {
    let Some((_, excerpts)) = text.split_once(SOURCE_SECTION) else {
        return Vec::new();
    };
    excerpts
        .lines()
        .filter_map(|line| {
            let (path, _) = line
                .strip_prefix('[')?
                .strip_suffix(']')?
                .rsplit_once('#')?;
            let path = serde_json::from_str::<String>(path).unwrap_or_else(|_| path.to_owned());
            let resolved = ws.resolve_read(&path).ok()?;
            (!related::sensitive_path(&path)
                && (SupportLang::from_path(&resolved).is_some()
                    || (allow_vue
                        && safe_source_path(&path)
                        && safe_source_path(&ws.rel(&resolved))
                        && vue_source(Path::new(&path))
                        && vue_source(&resolved))))
            .then_some(path)
        })
        .take(limit)
        .collect()
}
/// Declarations the project symbol index knows for this query. Optional: without an index, or when
/// it cannot answer, the lexical results stand alone.
fn indexed_declarations(ws: &Workspace, args: &Value, max_bytes: usize) -> String {
    let (Some(index), Some(query)) = (ws.symbols(), args["query"].as_str()) else {
        return String::new();
    };
    let Ok(scope) = ws.resolve_read(args["path"].as_str().unwrap_or(".")) else {
        return String::new();
    };
    let Ok(scope) = scope.strip_prefix(ws.root()) else {
        return String::new();
    };
    index
        .search(query, &scope.to_string_lossy(), MAX_SYMBOLS, max_bytes)
        .unwrap_or_default()
}
/// `related` defaults to true in behavior mode and false in exact mode; an explicit value wins.
fn related_enabled(args: &Value, exact: bool) -> Result<bool, String> {
    match args.get("related") {
        None | Some(Value::Null) => Ok(!exact),
        Some(Value::Bool(flag)) => Ok(*flag),
        Some(_) => Err("argument \"related\" must be a boolean".into()),
    }
}
/// Bounded related-evidence bundle for the top hits; empty when disabled or no room remains.
fn related_section(
    ws: &Workspace,
    args: &Value,
    exact: bool,
    hits: &[(&str, usize, usize, &str)],
    budget: usize,
) -> Result<related::Bundle, String> {
    if !related_enabled(args, exact)? || hits.is_empty() {
        return Ok(related::Bundle::default());
    }
    let scope = ws.resolve_read(opt_str(args, "path")?.unwrap_or("."))?;
    Ok(related_for(ws, &scope, hits, budget))
}
fn related_for(
    ws: &Workspace,
    scope: &Path,
    hits: &[(&str, usize, usize, &str)],
    budget: usize,
) -> related::Bundle {
    let targets: Vec<related::Target> = hits
        .iter()
        .take(related::MAX_TARGETS)
        .map(|(path, start, end, sha)| related::Target {
            path: (*path).to_owned(),
            start: *start,
            end: *end,
            sha256: (*sha).to_owned(),
        })
        .collect();
    related::render(ws, scope, &targets, budget.min(6 * 1024))
}
/// Within one file prefer a tighter explanation at equal relevance. Use the
/// same ordering for heap admission and presentation so ties stay deterministic.
fn order_key(
    score: usize,
    path: &str,
    start: usize,
    end: usize,
) -> (std::cmp::Reverse<usize>, &str, usize, usize) {
    (std::cmp::Reverse(score), path, end - start, start)
}

fn rank(a: &Evidence, b: &Evidence) -> std::cmp::Ordering {
    order_key(a.score, &a.path, a.start, a.end).cmp(&order_key(b.score, &b.path, b.start, b.end))
}

#[cfg(test)]
mod find_result_tests;
#[cfg(test)]
mod tests;
