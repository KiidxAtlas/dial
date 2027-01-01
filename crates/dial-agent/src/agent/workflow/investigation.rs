//! Bounded, turn-local detection of successful observations that add no new evidence.
//! Execute first: a source may have changed externally, and a reread can be legitimate.
use crate::{
    llm::ToolCall,
    runtime::{
        execution::{Completeness, ToolStatus},
        tool_output::ToolOutput,
    },
};
use std::{
    collections::VecDeque,
    hash::{Hash, Hasher},
};

#[derive(Default)]
pub(in crate::agent) struct InvestigationGuard {
    observations: VecDeque<(u64, String, usize)>,
    unchanged: usize,
}

/// Partial success (especially a batched read) can carry failures alongside known rows.
/// Neither duplicate detector may replace that result, even when its preview is identical.
fn reusable_output(output: &ToolOutput) -> bool {
    !output.is_error
        && ToolStatus::from_output(output) == ToolStatus::Ok
        && output.execution.captures.is_empty()
        && output.data.as_ref().is_none_or(|data| {
            data["complete"] != false && data["read_coverage"]["status"] != "partial"
        })
        && output.execution.output.as_ref().is_none_or(|integrity| {
            integrity.capture != Completeness::Partial
                && integrity.presentation != Completeness::Partial
        })
}

impl InvestigationGuard {
    pub fn observe_output(&mut self, call: &ToolCall, output: &ToolOutput) -> Option<String> {
        if !output.execution.changed_paths.is_empty() {
            self.forget();
            return None;
        }
        if !reusable_output(output) {
            return None;
        }
        match call.name.as_str() {
            "read" if !read_requires_render(&call.arguments) => {}
            "bash"
                if !crate::agent::memory::selfplay::is_check_call(call)
                    && call.arguments["background"] != true
                    && call.arguments["pty"] != true => {}
            "grep" | "glob" | "find" | "ast_search" => {}
            _ => return None,
        }
        let key = result_key(call, output);
        if let Some(advice) = self.repeat_known(key) {
            return Some(advice);
        }
        self.unchanged = 0;
        if self.observations.len() == 128 {
            self.observations.pop_front();
        }
        self.observations.push_back((key, call.id.clone(), 0));
        None
    }

    /// Forgets observations whose result the model no longer sees in full (compacted, pruned or
    /// superseded). A repeat of such a result is new evidence: it executes and returns full content.
    pub fn retain_visible(&mut self, visible: impl Fn(&str) -> bool) {
        self.observations.retain(|(_, id, _)| visible(id.as_str()));
    }

    /// Retains observations whose results remain verbatim after compaction, resetting repeat streaks.
    pub fn compact_retaining(&mut self, visible: impl Fn(&str) -> bool) {
        self.retain_visible(visible);
        for (_, _, repeats) in &mut self.observations {
            *repeats = 0;
        }
        self.unchanged = 0;
    }

    /// Releases all duplicate memory, e.g. after compaction rewrote the context.
    pub fn forget(&mut self) {
        self.observations.clear();
        self.unchanged = 0;
    }

    /// Count a retry of cached evidence without pretending the withheld tool executed.
    pub fn repeat_known(&mut self, key: u64) -> Option<String> {
        let (_, first, repeats) = self
            .observations
            .iter_mut()
            .find(|(seen, _, _)| *seen == key)?;
        *repeats += 1;
        self.unchanged = *repeats;
        Some(format!(
            "[Investigation check from dial] This observation is unchanged from tool call {first}. Reuse it or test a different possibility."
        ))
    }

    /// Several unchanged observations are not further investigation. Intervening reads, commands and
    /// failures cannot reset an observation's repeat count. Guidance escalates at each further multiple
    /// of four and never ends the turn: the repeated observation is already withheld.
    pub fn escalation(&self) -> Option<String> {
        (self.unchanged >= 4 && self.unchanged.is_multiple_of(4)).then(|| format!(
            "[Escalation from dial] This observation has now been repeated {} times unchanged and withheld each time. Its evidence is already in this conversation. Stop re-checking it: act on it, or run one check of a different kind.",
            self.unchanged
        ))
    }
}

/// Completion progress may ignore metadata, but suppressing a result requires the same
/// structured evidence too (for example, a search cursor or coverage receipt).
pub(in crate::agent) fn result_key(call: &ToolCall, output: &ToolOutput) -> u64 {
    let key = observation_key(call, &output.text);
    let Some(data) = &output.data else { return key };
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    key.hash(&mut hash);
    // Each run gets a new `execution_id`; it names the run, not what was observed.
    match data.as_object() {
        Some(fields) => fields
            .iter()
            .filter(|(name, _)| *name != "execution_id")
            .for_each(|field| field.hash(&mut hash)),
        None => data.hash(&mut hash),
    }
    hash.finish()
}

/// Shared result identity for duplicate detection and completion progress.
/// Source-tagged rows identify their own path/range; storage handles and range
/// footers are not new evidence. Unstructured observations retain their arguments.
pub(in crate::agent) fn observation_key(call: &ToolCall, text: &str) -> u64 {
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    call.name.hash(&mut hash);
    let anchored_read = call.name == "read"
        && text
            .lines()
            .next()
            .is_some_and(|line| source_header(line).is_some());
    if !anchored_read {
        crate::agent::safety::guard::normalized_arguments(call)
            .to_string()
            .hash(&mut hash);
    }
    for line in text.lines().filter(|line| {
        !(anchored_read && line.starts_with("[lines ")
            || call.name == "bash"
                && line.starts_with("[complete output: artifact://")
                && line.ends_with(']'))
    }) {
        line.hash(&mut hash);
    }
    hash.finish()
}

/// Progress identities of one successful observation. A lexical `find` is evidence by the rows it
/// shows (path, range and source revision) and by each complete scope it walked, so the same rows
/// under different wording are not new. A lexical result with neither is not progress at all.
pub(in crate::agent) fn progress_keys(
    call: &ToolCall,
    text: &str,
    data: Option<&serde_json::Value>,
) -> Vec<u64> {
    let whole_call = || vec![observation_key(call, text)];
    let Some(find) = data
        .filter(|_| call.name == "find")
        .and_then(|data| data.get("find"))
    else {
        return whole_call();
    };
    let mut identities: Vec<String> = find["shown"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|row| {
            format!(
                "span:{}:{}-{}@{}",
                row["path"].as_str().unwrap_or_default(),
                row["start"],
                row["end"],
                row["source_sha256"].as_str().unwrap_or_default()
            )
        })
        .collect();
    if find["complete"] == true {
        identities.push(format!(
            "scope:{}",
            find["scope"].as_str().unwrap_or_default()
        ));
    }
    // Capped or partial results that exposed no rows and no complete scope are not evidence.
    if identities.is_empty() {
        return Vec::new();
    }
    identities
        .iter()
        .map(|identity| {
            let mut hash = std::collections::hash_map::DefaultHasher::new();
            identity.hash(&mut hash);
            hash.finish()
        })
        .collect()
}

/// `path#TAG` of a read result's `[path#TAG]` header line. The tag names the file content, so a
/// changed file has a different header.
fn source_header(line: &str) -> Option<&str> {
    let inner = line.strip_prefix('[')?.strip_suffix(']')?;
    let (path, tag) = inner.rsplit_once('#')?;
    (!path.is_empty() && tag.len() == 4 && tag.bytes().all(|b| b.is_ascii_hexdigit()))
        .then_some(inner)
}

/// Inclusive source-line run a read result showed.
type Run = (u32, u32);

fn complete_row(line: &str) -> Option<u32> {
    if line.ends_with("…[truncated]") || line.ends_with("…[line truncated]") {
        return None;
    }
    line.split_once(':')?.0.parse().ok()
}

/// Whether a read shows nothing but complete rows and their headers, so a pointer loses no text.
fn only_source_rows(text: &str) -> bool {
    text.lines().all(|line| {
        line.is_empty()
            || source_header(line).is_some()
            || line.starts_with("[Source raw SHA256:")
            || line.starts_with("[lines ")
            || line
                .split_once(':')
                .is_some_and(|(number, _)| number.parse::<u32>().is_ok())
    }) && !text.contains("…[truncated]")
        && !text.contains("…[line truncated]")
}

/// Prefer the longest visible witness so overlapping reads need fewer citations.
fn visible_run<'a>(
    known: &'a [(Run, String)],
    next: u32,
    visible: &impl Fn(&str) -> bool,
) -> Option<&'a (Run, String)> {
    known
        .iter()
        .filter(|((from, to), id)| *from <= next && next <= *to && visible(id))
        .max_by_key(|((_, to), _)| *to)
}

/// The line runs each `[path#TAG]` section of a read result showed. Empty when the result is not
/// made of anchored rows, or when any section shows none (e.g. a per-path error), so that such a
/// result is never replaced by a pointer.
fn shown_runs(text: &str) -> Vec<(&str, Vec<Run>)> {
    let mut sections: Vec<(&str, Vec<Run>)> = Vec::new();
    for line in text.lines() {
        if let Some(header) = source_header(line) {
            sections.push((header, Vec::new()));
            continue;
        }
        let Some(number) = complete_row(line) else {
            continue;
        };
        let Some((_, runs)) = sections.last_mut() else {
            continue;
        };
        match runs.last_mut() {
            Some(last) if last.1.checked_add(1) == Some(number) => last.1 = number,
            _ => runs.push((number, number)),
        }
    }
    if sections.iter().any(|(_, runs)| runs.is_empty()) {
        sections.clear();
    }
    sections
}

/// Anchored rows in one file section of a `read` result above which dial suggests a structural
/// lookup first. A whole-file read past the output cap already returns an elided summary; this
/// covers the reads below the cap that still put hundreds of lines into the context.
pub(in crate::agent) const LARGE_READ_ROWS: u32 = 300;

/// A one-line `[hint]` for a successful `read` that returned at least [`LARGE_READ_ROWS`] rows of
/// one file whose type `outline` can parse. Reads that already named declarations (`:sym=`,
/// `:outline=`) get none. The hint shapes the next lookup; it never changes this result.
pub(in crate::agent) fn large_read_hint(
    call: &ToolCall,
    text: &str,
    outline: impl Fn(&str) -> bool,
) -> Option<String> {
    let args = &call.arguments;
    let requested = args["path"].as_str().into_iter().chain(
        args["paths"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|p| p.as_str()),
    );
    if requested.clone().any(|path| {
        path.contains(":sym=") || path.contains(":symbol=") || path.contains(":outline")
    }) || requested.clone().next().is_none()
    {
        return None;
    }
    let (path, rows) = shown_runs(text).into_iter().find_map(|(header, runs)| {
        let rows: u32 = runs.iter().map(|(a, b)| b - a + 1).sum();
        let (path, _) = header.rsplit_once('#')?;
        let path = serde_json::from_str::<String>(path).unwrap_or_else(|_| path.to_owned());
        (rows >= LARGE_READ_ROWS && outline(&path)).then_some((path, rows))
    })?;
    Some(format!(
        "[hint] This read returned {rows} lines of {path}. Start a file this size with `{path}:outline`, or `:sym=NAME` for one declaration, then read only the ranges you need."
    ))
}

/// Opening of the pointer that answers an identical re-read whose earlier full result is still shown.
pub(in crate::agent) const UNCHANGED_READ: &str = "[Unchanged read]";

/// Whether a withheld or replacement body is such a pointer rather than advice or the result itself.
pub(in crate::agent) fn is_unchanged_read(body: &str) -> bool {
    body.starts_with(UNCHANGED_READ)
}

/// Row reuse is insufficient when the caller explicitly needs rows or a supplemental view.
fn read_requires_render(args: &serde_json::Value) -> bool {
    ["fresh", "structural_context"]
        .into_iter()
        .any(|field| args[field].as_bool() == Some(true))
        || args["path"]
            .as_str()
            .into_iter()
            .chain(
                args["paths"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(serde_json::Value::as_str),
            )
            .any(|path| path.starts_with("artifact://"))
}

/// The short edit tag alone can collide. Bind range reuse to the raw revision when present,
/// without changing the source header consumed by the edit and outline parsers.
fn coverage_runs(text: &str) -> Vec<(String, Vec<Run>)> {
    let revisions = section_revisions(text);
    shown_runs(text)
        .into_iter()
        .map(|(header, runs)| {
            let revision = header.rsplit_once('#').and_then(|(path, _)| {
                if path.starts_with('"') {
                    revisions.get(&serde_json::from_str::<String>(path).ok()?)
                } else {
                    revisions.get(path)
                }
            });
            let key = match revision {
                Some(digest) => format!("{header}@{digest}"),
                None => header.to_owned(),
            };
            (key, runs)
        })
        .collect()
}

/// Turn-local source rows from native reads (including verified command views), edits,
/// discovery previews and byte-matched Eval output. Explicit fresh reads bypass reuse.
#[derive(Default)]
pub(in crate::agent) struct ReturnedReads {
    seen: std::collections::HashMap<String, (u64, String)>,
    /// Line runs shown in full by earlier calls, keyed by anchored header or Eval path and digest.
    shown: std::collections::HashMap<String, Vec<(Run, String)>>,
    native: ReadReuse,
}

impl ReturnedReads {
    const MAX_FILES: usize = 256;
    const MAX_RUNS_PER_FILE: usize = 64;

    /// Freeze only coverage whose original complete result is still in this controller's context.
    pub fn reusable(&self, still_full: impl Fn(&str) -> bool) -> ReadReuse {
        ReadReuse {
            files: self
                .native
                .files
                .iter()
                .filter_map(|(key, runs)| {
                    let runs: Vec<_> = runs
                        .iter()
                        .filter(|(_, id)| still_full(id))
                        .cloned()
                        .collect();
                    (!runs.is_empty()).then(|| (key.clone(), runs))
                })
                .collect(),
        }
    }

    /// Drops cached pointers and native coverage whose tool results are no longer shown in full.
    pub fn retain_visible(&mut self, still_full: impl Fn(&str) -> bool) {
        self.seen.retain(|_, (_, id)| still_full(id));
        for runs in self.shown.values_mut() {
            runs.retain(|(_, id)| still_full(id));
        }
        self.shown.retain(|_, runs| !runs.is_empty());
        self.native.retain_visible(still_full);
    }

    pub fn settle_output(
        &mut self,
        call: &ToolCall,
        output: &ToolOutput,
        still_full: impl Fn(&str) -> bool,
    ) -> Option<String> {
        if reusable_output(output) {
            if call.name == "eval" {
                self.remember_eval(call, output);
                return None;
            }
            return self.pointer(call, &output.text, false, still_full);
        }
        // A native byte budget may omit whole rows without clipping those shown. Keep
        // only complete, revision-bound rows for later reads; never hide this partial receipt.
        if call.name == "read"
            && !output.is_error
            && ToolStatus::from_output(output) == ToolStatus::Ok
            && output
                .data
                .as_ref()
                .is_some_and(|data| data["read_coverage"]["status"] == "partial")
        {
            self.native.remember(call, &output.text);
        }
        None
    }

    /// Callback reads are private to the interpreter unless a whole file actually reaches
    /// the model. Index only exact matches; never parse interpreter output as anchored rows.
    fn remember_eval(&mut self, call: &ToolCall, output: &ToolOutput) {
        if output.execution.eval_reads.is_empty() {
            return;
        }
        let Some(body) = output
            .data
            .as_ref()
            .filter(|data| data.to_string() == output.text)
        else {
            return;
        };
        for field in ["stdout", "value"] {
            let Some(text) = body[field].as_str() else {
                continue;
            };
            for content in std::iter::once(text).chain(text.strip_suffix('\n')) {
                if content.is_empty() || content.contains(['\r', '\0']) {
                    continue;
                }
                let digest = dial_core::sha256_hex(content);
                for (path, revision) in &output.execution.eval_reads {
                    if *revision == digest {
                        self.remember(
                            vec![(
                                format!("\0eval:{path}@{digest}"),
                                vec![(1, content.lines().count() as u32)],
                            )],
                            &call.id,
                        );
                    }
                }
            }
        }
    }

    /// Only for sections returned by the verified native shell renderer, never raw stdout.
    pub fn printed_section(
        &mut self,
        call: &ToolCall,
        text: &str,
        visible: impl Fn(&str) -> bool,
    ) -> Option<String> {
        let sections = coverage_runs(text);
        if let Some(pointer) = self.row_pointer(text, &sections, &visible) {
            return Some(pointer);
        }
        if let Some(mut view) = self.native.fold_rows(text, &visible, |_, _, _| {}) {
            // The section publisher restores the final newline when present.
            if text.ends_with('\n') {
                view.pop();
            }
            // Only the rows left in the view can anchor a later read.
            self.remember(coverage_runs(&view), &call.id);
            self.native.remember(call, &view);
            return Some(view);
        }
        self.remember(sections, &call.id);
        self.native.remember(call, text);
        None
    }

    fn row_pointer(
        &self,
        text: &str,
        sections: &[(String, Vec<Run>)],
        visible: &impl Fn(&str) -> bool,
    ) -> Option<String> {
        if !only_source_rows(text) {
            return None;
        }
        let ids = if let Some(ids) = self.covering(sections, visible) {
            ids
        } else {
            // Eval did not show an edit header. Keep the real read's header and row range.
            let [(key, runs)] = sections else { return None };
            let [(first, last)] = runs.as_slice() else {
                return None;
            };
            let (header, digest) = key.rsplit_once('@')?;
            let (path, _) = header.rsplit_once('#')?;
            let ids = self.covering(
                &[(format!("\0eval:{path}@{digest}"), runs.clone())],
                visible,
            )?;
            let pointer = format!(
                "{UNCHANGED_READ} Rows {first}-{last} in full file shown by Eval {}. Read with fresh=true for numbered rows.\n[{header}]",
                ids.join(", ")
            );
            return (pointer.len() < text.len()).then_some(pointer);
        };
        Self::pointer_text(text, &ids)
    }

    fn pointer_text(text: &str, ids: &[String]) -> Option<String> {
        let pointer = format!(
            "{UNCHANGED_READ} Fresh read succeeded; same rows in still-visible tool call {}. Reuse them.",
            ids.join(", ")
        );
        (pointer.len() < text.len()).then_some(pointer)
    }

    /// Pointer text to send instead of `text`, or None when the full result must be sent (and is recorded).
    /// A read is also answered by a pointer when every line it shows lies inside lines an earlier
    /// read of the same unchanged file returned, and those results are still shown in full.
    pub fn pointer(
        &mut self,
        call: &ToolCall,
        text: &str,
        is_error: bool,
        still_full: impl Fn(&str) -> bool,
    ) -> Option<String> {
        if is_error {
            return None;
        }
        if is_unchanged_read(text) {
            return Some(text.to_owned());
        }
        if matches!(call.name.as_str(), "edit" | "write")
            || crate::tools::surface::families::is_file_search(&call.name)
        {
            self.native.remember(call, text);
            self.remember(coverage_runs(text), &call.id);
            return None;
        }
        if call.name != "read" {
            return None;
        }
        let target = ["path", "paths", "offset", "limit"]
            .map(|name| call.arguments[name].to_string())
            .join("\0");
        let key = observation_key(call, text);
        let sections = coverage_runs(text);
        if !read_requires_render(&call.arguments) {
            if let Some((previous, id)) = self.seen.get(&target)
                && *previous == key
                && still_full(id)
                && let Some(pointer) = Self::pointer_text(text, std::slice::from_ref(id))
            {
                return Some(pointer);
            }
            if let Some(pointer) = self.row_pointer(text, &sections, &still_full) {
                return Some(pointer);
            }
        }
        if self.seen.len() >= 256 {
            self.seen.clear();
        }
        self.seen.insert(target, (key, call.id.clone()));
        self.remember(sections, &call.id);
        self.native.remember(call, text);
        None
    }

    fn remember(&mut self, sections: Vec<(String, Vec<Run>)>, id: &str) {
        for (header, runs) in sections {
            if self.shown.len() >= Self::MAX_FILES && !self.shown.contains_key(&header) {
                self.shown.clear();
            }
            let known = self.shown.entry(header).or_default();
            known.extend(runs.into_iter().map(|run| (run, id.to_owned())));
            if known.len() > Self::MAX_RUNS_PER_FILE {
                known.drain(..known.len() - Self::MAX_RUNS_PER_FILE);
            }
        }
    }

    /// Calls whose still-visible results together contain every line of `sections`.
    fn covering(
        &self,
        sections: &[(String, Vec<Run>)],
        still_full: &impl Fn(&str) -> bool,
    ) -> Option<Vec<String>> {
        if sections.is_empty() {
            return None;
        }
        let mut ids: Vec<String> = Vec::new();
        for (header, runs) in sections {
            let known = self.shown.get(header)?;
            for &(first, last) in runs {
                let mut next = first;
                loop {
                    let ((_, to), id) = visible_run(known, next, still_full)?;
                    if !ids.contains(id) {
                        ids.push(id.clone());
                    }
                    if *to >= last {
                        break;
                    }
                    next = to + 1;
                }
            }
        }
        Some(ids)
    }
}

/// Visible, complete source rows, indexed by canonical display path and full raw-file SHA-256.
/// No raw shell output, short tags, missing rows or hidden/pruned results confer coverage.
#[derive(Clone, Default)]
pub(in crate::agent) struct ReadReuse {
    files: std::collections::BTreeMap<(String, String), Vec<(Run, String)>>,
}

impl ReadReuse {
    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    pub fn retain_visible(&mut self, still_full: impl Fn(&str) -> bool) {
        for runs in self.files.values_mut() {
            runs.retain(|(_, id)| still_full(id));
        }
        self.files.retain(|_, runs| !runs.is_empty());
    }

    fn remember(&mut self, call: &ToolCall, text: &str) {
        for (header, runs) in shown_runs(text) {
            let marker = format!("[{header}]\n");
            let Some((path, revision)) = text
                .split_once(&marker)
                .and_then(|(_, rest)| section_revision(header, rest.lines().next()?))
            else {
                continue;
            };
            let key = (path, revision.to_owned());
            if self.files.len() >= ReturnedReads::MAX_FILES && !self.files.contains_key(&key) {
                self.files.clear();
            }
            let known = self.files.entry(key).or_default();
            known.extend(runs.into_iter().map(|run| (run, call.id.clone())));
            if known.len() > ReturnedReads::MAX_RUNS_PER_FILE {
                known.drain(..known.len() - ReturnedReads::MAX_RUNS_PER_FILE);
            }
        }
    }

    /// Only fold complete numbered rows in revision-bound native sections. Keep navigation,
    /// edit headers and new rows verbatim, and never replace a run with a longer citation.
    fn fold_rows(
        &self,
        text: &str,
        visible: &impl Fn(&str) -> bool,
        mut cite: impl FnMut(&str, Run, &str),
    ) -> Option<String> {
        let mut view = String::with_capacity(text.len());
        let mut path = String::new();
        let mut known: &[(Run, String)] = &[];
        let mut lines = text.split_inclusive('\n').peekable();
        let number = |line: &str| complete_row(line.trim_end_matches(['\r', '\n']));
        while let Some(line) = lines.next() {
            if let Some(header) = source_header(line.trim_end()) {
                let (name, revision) = section_revision(header, lines.peek()?.trim_end())?;
                path = name;
                known = self
                    .files
                    .get(&(path.clone(), revision.to_owned()))
                    .map_or(&[], Vec::as_slice);
            }
            let Some((start, ((_, end), id))) =
                number(line).and_then(|n| visible_run(known, n, visible).map(|run| (n, run)))
            else {
                view.push_str(line);
                continue;
            };
            let offset = view.len();
            view.push_str(line);
            let mut last = start;
            while last < *end && lines.peek().and_then(|line| number(line)) == Some(last + 1) {
                view.push_str(lines.next()?);
                last += 1;
            }
            let newline = if view.ends_with('\n') { "\n" } else { "" };
            let note = format!("[Rows {start}-{last} already visible in {id}]{newline}");
            if note.len() < view.len() - offset {
                cite(&path, (start, last), id);
                view.truncate(offset);
                view.push_str(&note);
            }
        }
        if view.len() >= text.len() {
            return None;
        }
        Some(view)
    }

    /// Whole-file reads may be summarized or paged, so only fold after the native renderer
    /// has chosen the representation and restored edit witnesses. Its coverage stays intact.
    fn fold_rendered(&self, mut output: ToolOutput) -> ToolOutput {
        use serde_json::json;
        if !reusable_output(&output) {
            return output;
        }
        let Some(data) = output.data.as_mut() else {
            return output;
        };
        let numbered = |receipt: &serde_json::Value| {
            receipt["status"] == "complete" && receipt["source_sha256"].is_string()
        };
        if !numbered(&data["read_coverage"])
            && !data["targets"].as_array().is_some_and(|targets| {
                !targets.is_empty() && targets.iter().all(|target| numbered(&target["coverage"]))
            })
        {
            return output;
        }
        let mut covered = Vec::new();
        if let Some(view) = self.fold_rows(&output.text, &|_| true, |path, range, id| {
            covered.push(json!({"path":path,"range":range,"call_id":id}));
        }) {
            // With no new row left, the publisher's unchanged-read pointer replaces the whole
            // result, and repeat guards recognize it.
            if only_source_rows(&output.text)
                && !view.lines().any(|line| complete_row(line).is_some())
            {
                return output;
            }
            output.text = view;
            data["read_reuse"] = json!({"covered":covered,"fully_reused":false});
        }
        output
    }

    /// Execute an already-admitted native read, replacing covered ranges with evidence links.
    /// Source hashing is still performed; a reused receipt is not a new file observation/check.
    pub fn execute(
        &self,
        workspace: &crate::tools::Workspace,
        args: &serde_json::Value,
        mut read: impl FnMut(&serde_json::Value) -> crate::runtime::tool_output::ToolOutput,
    ) -> crate::runtime::tool_output::ToolOutput {
        use crate::runtime::tool_output::ToolOutput;
        use serde_json::json;
        if self.is_empty() || read_requires_render(args) {
            return read(args);
        }
        if args
            .get("paths")
            .and_then(serde_json::Value::as_array)
            .is_some()
            && args.get("path").is_none_or(serde_json::Value::is_null)
            && args.get("format").is_none_or(serde_json::Value::is_null)
        {
            return self
                .execute_paths(workspace, args, &mut read)
                .unwrap_or_else(|| self.fold_rendered(read(args)));
        }
        let Some(selection) = workspace.native_read_selection(args) else {
            return self
                .delta(workspace, args, &mut read)
                .unwrap_or_else(|| self.fold_rendered(read(args)));
        };
        let Some(known) = self
            .files
            .get(&(selection.path.clone(), selection.revision.clone()))
        else {
            return self
                .delta(workspace, args, &mut read)
                .unwrap_or_else(|| read(args));
        };
        let mut missing = Vec::new();
        let mut covered = Vec::new();
        for &(first, last) in &selection.ranges {
            let mut next = first;
            while next <= last {
                if let Some(((.., end), id)) = known
                    .iter()
                    .filter(|((start, end), _)| *start <= next && next <= *end)
                    .max_by_key(|((_, end), _)| *end)
                {
                    let end = (*end).min(last);
                    // A pointer must not trap edit recovery after its source witness was evicted.
                    if !selection
                        .witnessed_ranges
                        .iter()
                        .any(|&(from, to)| from <= next && end <= to)
                    {
                        return read(args);
                    }
                    covered.push(json!({"range":[next,end],"call_id":id}));
                    next = end + 1;
                } else {
                    let end = known
                        .iter()
                        .filter(|((start, _), _)| *start > next)
                        .map(|((start, _), _)| start - 1)
                        .min()
                        .unwrap_or(last)
                        .min(last);
                    missing.push((next, end));
                    next = end + 1;
                }
            }
        }
        if covered.is_empty() {
            return read(args);
        }
        let ids = covered
            .iter()
            .filter_map(|part| part["call_id"].as_str())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>()
            .join(", ");
        let fully_reused = missing.is_empty();
        let pointer = format!(
            "{UNCHANGED_READ} Source SHA-256 revalidated; requested rows are already in visible tool call(s) {ids}. No native read executed; reuse that evidence."
        );
        // Reusing tiny rows must not cost more than returning them. The requested source rows and
        // any revision header the model sees are a lower bound on the native read's visible size.
        let header = visible_revision_bytes(workspace, &selection.revision);
        if fully_reused
            && workspace
                .resolve_read_target(&selection.path)
                .ok()
                .and_then(|path| std::fs::read(path).ok())
                .is_none_or(|source| {
                    pointer.len() >= header + requested_bytes(&source, &selection.ranges)
                })
        {
            return read(args);
        }
        let mut output = if fully_reused {
            ToolOutput::ok(pointer)
        } else {
            let ranges = missing
                .iter()
                .map(|(first, last)| format!("{first}-{last}"))
                .collect::<Vec<_>>()
                .join(",");
            let mut narrowed = args.clone();
            let object = narrowed.as_object_mut().expect("validated read arguments");
            object.remove("offset");
            object.remove("limit");
            object.insert("path".into(), json!(format!("{}:{ranges}", selection.path)));
            // Literal colon-containing filenames win over selectors in the native parser.
            // Never let narrowing accidentally change the requested target.
            if workspace
                .resolve_read_target(narrowed["path"].as_str().expect("read path"))
                .ok()
                != workspace.resolve_read_target(&selection.path).ok()
            {
                return read(args);
            }
            let mut output = read(&narrowed);
            let expected = format!("[Source raw SHA256:{}]", selection.revision);
            if !output.is_error && output.text.lines().nth(1) != Some(expected.as_str()) {
                // Only the native section header authenticates its revision, never source content.
                // An external edit raced the narrowed read. Deliver the original selection of
                // the new version rather than mixing old coverage with its missing rows.
                return read(args);
            }
            if output.is_error {
                return output;
            }
            let reused = covered
                .iter()
                .map(|part| {
                    format!(
                        "{}-{} (call {})",
                        part["range"][0],
                        part["range"][1],
                        part["call_id"].as_str().expect("coverage call ID")
                    )
                })
                .collect::<Vec<_>>()
                .join(", ");
            output.text.push_str(&format!("\n[Read reuse] Requested ranges {reused} are already visible; only missing ranges {ranges} were sent to the native read renderer."));
            output
        };
        output.data.get_or_insert_with(|| json!({}))["read_reuse"] = json!({
            "path":selection.path,"source_sha256":selection.revision,
            "covered":covered,"executed_ranges":missing,"fully_reused":fully_reused
        });
        output
    }

    /// A read of a file that changed after a still-visible earlier read: send only the changed
    /// lines, with a note mapping the unchanged ones onto that earlier call. `None` falls back to
    /// an ordinary read (no visible earlier revision, unmappable change, or a racing edit).
    fn delta(
        &self,
        workspace: &crate::tools::Workspace,
        args: &serde_json::Value,
        read: &mut impl FnMut(&serde_json::Value) -> crate::runtime::tool_output::ToolOutput,
    ) -> Option<crate::runtime::tool_output::ToolOutput> {
        use crate::runtime::tool_output::ToolOutput;
        use serde_json::json;
        // The selection's canonical path; an unqualified whole-file read is probed as its first page.
        let mut probe = args.clone();
        if args.get("offset").is_none_or(serde_json::Value::is_null)
            && args.get("limit").is_none_or(serde_json::Value::is_null)
        {
            probe["limit"] = json!(2000);
        }
        let target = workspace.native_read_selection(&probe)?.path;
        let (revision, plan) = self
            .files
            .range((target.clone(), String::new())..)
            .take_while(|((path, _), _)| *path == target)
            .find_map(|((_, revision), runs)| {
                workspace
                    .read_delta_plan(args, revision, runs)
                    .map(|plan| (revision.clone(), plan))
            })?;
        let note = plan.note(&revision);
        let covered: Vec<_> = plan
            .covered
            .iter()
            .map(|run| {
                json!({"range":[run.current.0,run.current.1],
                    "earlier_range":[run.earlier.0,run.earlier.1],"call_id":run.call_id})
            })
            .collect();
        let mut output = if plan.missing.is_empty() {
            ToolOutput::ok(note)
        } else {
            let ranges = plan
                .missing
                .iter()
                .map(|(first, last)| format!("{first}-{last}"))
                .collect::<Vec<_>>()
                .join(",");
            let mut narrowed = args.clone();
            let object = narrowed.as_object_mut()?;
            object.remove("offset");
            object.remove("limit");
            let narrowed_path = format!("{target}:{ranges}");
            if workspace.resolve_read_target(&narrowed_path).ok()
                != workspace.resolve_read_target(&target).ok()
            {
                return None;
            }
            object.insert("path".into(), json!(narrowed_path));
            let mut output = read(&narrowed);
            let expected = format!("[Source raw SHA256:{}]", plan.revision);
            if output.is_error || output.text.lines().nth(1) != Some(expected.as_str()) {
                // The file changed again between planning and reading.
                return None;
            }
            output.text.push_str(&format!("\n{note}"));
            output
        };
        output.data.get_or_insert_with(|| json!({}))["read_reuse"] = json!({
            "path":plan.path,"source_sha256":plan.revision,"earlier_sha256":revision,
            "covered":covered,"executed_ranges":plan.missing,
            "fully_reused":plan.missing.is_empty(),"delta":true
        });
        Some(output)
    }

    /// Reuse or narrow each target of a batched `read(paths: [...])` call. Targets without visible
    /// coverage pass through unchanged; racing edits or budget omissions fall back to `read(args)`.
    fn execute_paths(
        &self,
        workspace: &crate::tools::Workspace,
        args: &serde_json::Value,
        read: &mut impl FnMut(&serde_json::Value) -> crate::runtime::tool_output::ToolOutput,
    ) -> Option<crate::runtime::tool_output::ToolOutput> {
        use crate::runtime::tool_output::ToolOutput;
        use serde_json::{Value, json};
        let targets: Vec<&str> = args["paths"]
            .as_array()?
            .iter()
            .map(Value::as_str)
            .collect::<Option<Vec<_>>>()?;
        if targets.is_empty() || targets.len() > 16 {
            return None;
        }
        let has_outer_window = args.get("offset").is_some_and(|v| !v.is_null())
            || args.get("limit").is_some_and(|v| !v.is_null());
        let mut base_single = args.clone();
        base_single.as_object_mut()?.remove("paths");

        enum TargetPlan {
            Passthrough,
            Unchanged {
                path: String,
                revision: String,
                ranges: Vec<(u32, u32)>,
                covered: Vec<Value>,
                missing: Vec<(u32, u32)>,
                narrowed_path: Option<String>,
            },
            Delta {
                path: String,
                revision: String,
                covered: Vec<Value>,
                missing: Vec<(u32, u32)>,
                note: String,
                narrowed_path: Option<String>,
            },
        }

        let mut plans = Vec::with_capacity(targets.len());
        let mut any_reused = false;
        let mut any_passthrough = false;
        let mut any_narrowed = false;
        let mut any_delta = false;

        for &target in &targets {
            let mut entry_args = base_single.clone();
            entry_args["path"] = json!(target);
            let plan = if let Some(selection) = workspace.native_read_selection(&entry_args)
                && let Some(known) = self
                    .files
                    .get(&(selection.path.clone(), selection.revision.clone()))
            {
                let mut missing = Vec::new();
                let mut covered = Vec::new();
                let mut witness_missing = false;
                for &(first, last) in &selection.ranges {
                    let mut next = first;
                    while next <= last {
                        if let Some(((.., end), id)) = known
                            .iter()
                            .filter(|((start, end), _)| *start <= next && next <= *end)
                            .max_by_key(|((_, end), _)| *end)
                        {
                            let end = (*end).min(last);
                            if !selection
                                .witnessed_ranges
                                .iter()
                                .any(|&(from, to)| from <= next && end <= to)
                            {
                                witness_missing = true;
                                break;
                            }
                            covered.push(json!({"path": selection.path, "range": [next, end], "call_id": id}));
                            next = end + 1;
                        } else {
                            let end = known
                                .iter()
                                .filter(|((start, _), _)| *start > next)
                                .map(|((start, _), _)| start - 1)
                                .min()
                                .unwrap_or(last)
                                .min(last);
                            missing.push((next, end));
                            next = end + 1;
                        }
                    }
                    if witness_missing {
                        break;
                    }
                }
                if witness_missing || covered.is_empty() {
                    TargetPlan::Passthrough
                } else if missing.is_empty() {
                    TargetPlan::Unchanged {
                        path: selection.path,
                        revision: selection.revision,
                        ranges: selection.ranges,
                        covered,
                        missing,
                        narrowed_path: None,
                    }
                } else {
                    let ranges_spec = missing
                        .iter()
                        .map(|(first, last)| format!("{first}-{last}"))
                        .collect::<Vec<_>>()
                        .join(",");
                    let narrowed_path = format!("{}:{ranges_spec}", selection.path);
                    if workspace.resolve_read_target(&narrowed_path).ok()
                        == workspace.resolve_read_target(&selection.path).ok()
                    {
                        TargetPlan::Unchanged {
                            path: selection.path,
                            revision: selection.revision,
                            ranges: selection.ranges,
                            covered,
                            missing,
                            narrowed_path: Some(narrowed_path),
                        }
                    } else {
                        TargetPlan::Passthrough
                    }
                }
            } else {
                // Check for a delta against a visible earlier revision of this target.
                let mut probe = entry_args.clone();
                if entry_args.get("offset").is_none_or(Value::is_null)
                    && entry_args.get("limit").is_none_or(Value::is_null)
                {
                    probe["limit"] = json!(2000);
                }
                let delta_plan = workspace
                    .native_read_selection(&probe)
                    .map(|sel| sel.path)
                    .and_then(|target_path| {
                        let (earlier_revision, plan) = self
                            .files
                            .range((target_path.clone(), String::new())..)
                            .take_while(|((path, _), _)| *path == target_path)
                            .find_map(|((_, rev), runs)| {
                                workspace
                                    .read_delta_plan(&entry_args, rev, runs)
                                    .map(|plan| (rev.clone(), plan))
                            })?;
                        let note = plan.note(&earlier_revision);
                        let covered: Vec<_> = plan
                            .covered
                            .iter()
                            .map(|run| {
                                json!({
                                    "path": plan.path,
                                    "range": [run.current.0, run.current.1],
                                    "earlier_range": [run.earlier.0, run.earlier.1],
                                    "call_id": run.call_id,
                                })
                            })
                            .collect();
                        let narrowed_path = if plan.missing.is_empty() {
                            None
                        } else {
                            let ranges_spec = plan
                                .missing
                                .iter()
                                .map(|(first, last)| format!("{first}-{last}"))
                                .collect::<Vec<_>>()
                                .join(",");
                            let narrowed_path = format!("{target_path}:{ranges_spec}");
                            if workspace.resolve_read_target(&narrowed_path).ok()
                                != workspace.resolve_read_target(&target_path).ok()
                            {
                                return None;
                            }
                            Some(narrowed_path)
                        };
                        Some(TargetPlan::Delta {
                            path: plan.path,
                            revision: plan.revision,
                            covered,
                            missing: plan.missing,
                            note,
                            narrowed_path,
                        })
                    });
                delta_plan.unwrap_or(TargetPlan::Passthrough)
            };
            match &plan {
                TargetPlan::Passthrough => any_passthrough = true,
                TargetPlan::Unchanged { narrowed_path, .. } => {
                    any_reused = true;
                    any_narrowed |= narrowed_path.is_some();
                }
                TargetPlan::Delta { narrowed_path, .. } => {
                    any_reused = true;
                    any_delta = true;
                    any_narrowed |= narrowed_path.is_some();
                }
            }
            plans.push(plan);
        }

        if !any_reused || (has_outer_window && any_passthrough && any_narrowed) {
            return None;
        }

        let mut all_covered = Vec::new();
        let mut all_missing = Vec::new();
        let mut all_ids = std::collections::BTreeSet::new();
        let mut effective_targets: Vec<String> = Vec::new();
        let mut expected_revisions: Vec<(String, String)> = Vec::new();
        let mut reuse_notes: Vec<String> = Vec::new();
        let mut delta_notes: Vec<String> = Vec::new();
        let unchanged_only = !any_passthrough && !any_delta && !any_narrowed;
        let mut total_unchanged_bytes: usize = 0;

        for (target, plan) in targets.iter().zip(plans) {
            match plan {
                TargetPlan::Passthrough => {
                    effective_targets.push((*target).to_owned());
                }
                TargetPlan::Unchanged {
                    path,
                    revision,
                    ranges,
                    covered,
                    missing,
                    narrowed_path,
                } => {
                    if unchanged_only {
                        let header = visible_revision_bytes(workspace, &revision);
                        let source = workspace
                            .resolve_read_target(&path)
                            .ok()
                            .and_then(|resolved| std::fs::read(resolved).ok())?;
                        total_unchanged_bytes = total_unchanged_bytes
                            .saturating_add(header + requested_bytes(&source, &ranges));
                    }
                    let summary = covered
                        .iter()
                        .map(|part| {
                            let id = part["call_id"].as_str().unwrap_or("");
                            all_ids.insert(id.to_owned());
                            format!(
                                "{path}:{}-{} (call {id})",
                                part["range"][0], part["range"][1]
                            )
                        })
                        .collect::<Vec<_>>()
                        .join(", ");
                    all_covered.extend(covered);
                    if let Some(narrowed) = narrowed_path {
                        let missing_spec = missing
                            .iter()
                            .map(|(first, last)| format!("{first}-{last}"))
                            .collect::<Vec<_>>()
                            .join(",");
                        reuse_notes.push(format!(
                            "{summary} already visible; read only {path}:{missing_spec}"
                        ));
                        all_missing.extend(missing);
                        effective_targets.push(narrowed);
                        expected_revisions.push((path, revision));
                    } else {
                        reuse_notes.push(format!("{summary} already visible"));
                    }
                }
                TargetPlan::Delta {
                    path,
                    revision,
                    covered,
                    missing,
                    note,
                    narrowed_path,
                } => {
                    for part in &covered {
                        if let Some(id) = part["call_id"].as_str() {
                            all_ids.insert(id.to_owned());
                        }
                    }
                    all_covered.extend(covered);
                    all_missing.extend(missing);
                    delta_notes.push(note);
                    if let Some(narrowed) = narrowed_path {
                        effective_targets.push(narrowed);
                        expected_revisions.push((path, revision));
                    }
                }
            }
        }

        if effective_targets.is_empty() {
            if unchanged_only {
                let ids = all_ids.into_iter().collect::<Vec<_>>().join(", ");
                let pointer = format!(
                    "{UNCHANGED_READ} Source SHA-256 revalidated; requested rows are already in visible tool call(s) {ids}. No native read executed; reuse that evidence."
                );
                if pointer.len() >= total_unchanged_bytes {
                    return None;
                }
                let mut output = ToolOutput::ok(pointer);
                output.data = Some(json!({"read_reuse": {
                    "covered": all_covered,
                    "executed_ranges": all_missing,
                    "fully_reused": true,
                }}));
                return Some(output);
            }
            let mut sections = Vec::new();
            if !reuse_notes.is_empty() {
                sections.push(format!("[Read reuse] {}.", reuse_notes.join("; ")));
            }
            sections.extend(delta_notes);
            let mut output = ToolOutput::ok(sections.join("\n"));
            output.data = Some(json!({"read_reuse": {
                "covered": all_covered,
                "executed_ranges": all_missing,
                "fully_reused": true,
                "delta": any_delta,
            }}));
            return Some(output);
        }

        let mut narrowed_args = args.clone();
        let object = narrowed_args.as_object_mut()?;
        if any_narrowed {
            object.remove("offset");
            object.remove("limit");
        }
        object.insert("paths".into(), json!(effective_targets));
        let mut output = read(&narrowed_args);
        if output.is_error {
            return Some(output);
        }
        let revisions = section_revisions(&output.text);
        for (path, expected) in &expected_revisions {
            if revisions.get(path.as_str()).copied() != Some(expected.as_str()) {
                // An external edit raced or the shared budget omitted a narrowed section.
                // Retry the original batch intact, bypassing post-render folding too.
                return Some(read(args));
            }
        }
        if !reuse_notes.is_empty() {
            output
                .text
                .push_str(&format!("\n[Read reuse] {}.", reuse_notes.join("; ")));
        }
        for note in delta_notes {
            output.text.push('\n');
            output.text.push_str(&note);
        }
        let reuse_meta = json!({
            "covered": all_covered,
            "executed_ranges": all_missing,
            "fully_reused": false,
            "delta": any_delta,
        });
        match output.data.as_mut().and_then(Value::as_object_mut) {
            Some(map) => {
                map.insert("read_reuse".into(), reuse_meta);
            }
            None => {
                output.data = Some(json!({"read_reuse": reuse_meta}));
            }
        }
        Some(output)
    }
}

/// Authenticated `[path#TAG]` -> `[Source raw SHA256:...]` pairs parsed from native section headers.
/// Source rows always start with a line number, so source text cannot spoof column-0 headers.
fn section_revisions(text: &str) -> std::collections::HashMap<String, &str> {
    let mut out = std::collections::HashMap::new();
    let mut lines = text.lines().peekable();
    while let Some(line) = lines.next() {
        let Some(header) = source_header(line) else {
            continue;
        };
        let Some((path, rev)) = lines.peek().and_then(|line| section_revision(header, line)) else {
            continue;
        };
        lines.next();
        out.insert(path, rev);
    }
    out
}

fn section_revision<'a>(header: &str, line: &'a str) -> Option<(String, &'a str)> {
    let (path, _) = header.rsplit_once('#')?;
    let revision = line
        .strip_prefix("[Source raw SHA256:")?
        .strip_suffix(']')
        .filter(|rev| rev.len() == 64 && rev.bytes().all(|b| b.is_ascii_hexdigit()))?;
    let path = if path.starts_with('"') {
        serde_json::from_str(path).ok()?
    } else {
        path.to_owned()
    };
    Some((path, revision))
}

/// Bytes the model sees of a read's revision header: none under hashline editing, where
/// `window::file_handles` leaves it out of the model's copy.
fn visible_revision_bytes(workspace: &crate::tools::Workspace, revision: &str) -> usize {
    if workspace.edit_mode() == crate::config::types::EditMode::Hashline {
        0
    } else {
        format!("[Source raw SHA256:{revision}]\n").len()
    }
}

/// Bytes of the requested 1-based inclusive line ranges in `source`.
fn requested_bytes(source: &[u8], ranges: &[(u32, u32)]) -> usize {
    source
        .split_inclusive(|&byte| byte == b'\n')
        .enumerate()
        .filter(|(index, _)| {
            let line = *index as u32 + 1;
            ranges
                .iter()
                .any(|&(first, last)| first <= line && line <= last)
        })
        .map(|(_, line)| line.len())
        .sum()
}

#[cfg(test)]
mod tests;
