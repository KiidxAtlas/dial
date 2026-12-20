//! Optional display-only planning. Neither the projected JSON nor the preview
//! output ever enters dispatch, the model's context or the execution journal.
use super::*;
use crate::agent::run::public_tools;

pub(in crate::agent) struct Policy {
    pub(in crate::agent) workspace: Workspace,
    pub(in crate::agent) approval: Approval,
    pub(in crate::agent) rules: Vec<approval::PermissionRule>,
}

const MAX_ARGUMENTS: usize = 64 * 1024;
const MAX_SNAPSHOTS: usize = 64;
const INTERVAL: Duration = Duration::from_millis(160);

// Only close a string containing proposed text. Never synthesize a path,
// incomplete escape, operation or permission flag. Require the ordinary target
// parser to accept the projection, including all rename destinations.
fn project(raw: &str) -> Option<Value> {
    if let Ok(value) = serde_json::from_str(raw) {
        return Some(value);
    }
    for suffix in ["\"}", "\"}]}"] {
        let Ok(mut args) = serde_json::from_str::<Value>(&format!("{raw}\\u0000{suffix}")) else {
            continue;
        };
        let input = args.get("input").is_some();
        let body = if input {
            &mut args["input"]
        } else if args.get("new_string").is_some() {
            &mut args["new_string"]
        } else {
            args.get_mut("edits")?
                .as_array_mut()?
                .last_mut()?
                .get_mut("diff")?
        };
        let text = body.as_str()?.strip_suffix('\0')?;
        if text.is_empty() || text.contains('\0') {
            return None;
        }
        // For line grammars wait for a complete header. A trailing path
        // fragment (including a move destination) is not a declared target.
        if input
            && (!text.contains('\n')
                || text
                    .rsplit('\n')
                    .next()?
                    .trim_start()
                    .starts_with(['*', '['])
                || text.rsplit('\n').next()?.starts_with("MV "))
        {
            return None;
        }
        *body = Value::String(
            if input
                && text.starts_with("*** Begin Patch")
                && !text.trim_end().ends_with("*** End Patch")
            {
                format!("{text}\n*** End Patch")
            } else {
                text.to_owned()
            },
        );
        return Some(args);
    }
    None
}

impl Policy {
    fn preview(
        &self,
        raw: &str,
        id: &str,
        sent: &[Value],
        cancelled: &AtomicBool,
    ) -> Option<String> {
        let mut call = ToolCall {
            id: id.into(),
            name: "edit".into(),
            arguments: project(raw)?,
            malformed_arguments: false,
        };
        public_tools::decode(&mut call, sent).ok()?;
        if call.name != "edit" || cancelled.load(Ordering::SeqCst) {
            return None;
        }
        let targets = tools::editing_targets(self.workspace.edit_mode(), &call.arguments).ok()?;
        if targets.len() > 4 {
            return None;
        }
        let paths = targets
            .iter()
            .map(|path| self.workspace.resolve(path))
            .collect::<std::result::Result<Vec<_>, _>>()
            .ok()?;
        if !approval::edit_preview_allowed(
            self.approval,
            &self.rules,
            self.workspace.root(),
            &call,
            &paths,
        ) || cancelled.load(Ordering::SeqCst)
        {
            return None;
        }
        let output = tools::preview_edit_streaming(&self.workspace, &call.arguments);
        if output.is_error {
            return None;
        }
        // Receipts contain speculative revision hashes meant for a model
        // after commit. Keep the visible space for the actual proposed change.
        let mut text = output
            .text
            .lines()
            .filter(|line| {
                !line.starts_with("[Source raw SHA256:")
                    && *line != "Preview only; no files modified."
            })
            .collect::<Vec<_>>()
            .join("\n");
        // The native diff itself caps at 60 rows. Once clipped, keep the
        // target and show the newest *authored* lines, not just a static head.
        if text.len() > 4096 || text.contains("[diff preview truncated;") {
            let args = &call.arguments;
            let proposal = args["new_string"]
                .as_str()
                .or_else(|| args["input"].as_str())
                .or_else(|| args["edits"].as_array()?.last()?["diff"].as_str());
            let (label, tail) =
                proposal.map_or(("…", text.as_str()), |p| ("… latest proposal", p));
            let start = tail.ceil_char_boundary(tail.len().saturating_sub(3740));
            let header = text.lines().next().unwrap_or_default();
            text = format!(
                "{}\n{label}\n{}",
                &header[..header.floor_char_boundary(300)],
                &tail[start..]
            );
        }
        Some(text)
    }
}

#[derive(Default)]
struct Draft {
    id: String,
    raw: String,
    shown: String,
    dirty: bool,
    closed: bool,
}

/// At most one read-only planner in flight, with no backlog. Coalesce fragments
/// on the UI thread and drop old results on retry, completion or cancellation.
#[derive(Default)]
pub(super) struct Drafts<'scope> {
    calls: BTreeMap<u64, Draft>,
    worker: Option<Planner<'scope>>,
    last: Option<Instant>,
    samples: usize,
}

struct Planner<'scope> {
    index: Option<u64>,
    handle: thread::ScopedJoinHandle<'scope, Option<String>>,
}

impl<'scope> Drafts<'scope> {
    pub(super) fn append(
        &mut self,
        index: u64,
        id: &str,
        name: &str,
        delta: &str,
        ui: &mut dyn Ui,
    ) {
        if !self.calls.contains_key(&index) && (name != "edit" || self.calls.len() >= 4) {
            return;
        }
        let draft = self.calls.entry(index).or_default();
        if draft.closed {
            return;
        }
        if (!name.is_empty() && name != "edit")
            || self.samples >= MAX_SNAPSHOTS
            || id.len() > 512
            || (!draft.id.is_empty() && !id.is_empty() && draft.id != id)
            || delta.len() > MAX_ARGUMENTS - draft.raw.len()
        {
            self.close(index, ui);
            return;
        }
        if draft.id.is_empty() && !id.is_empty() {
            draft.id = id.to_owned();
        }
        draft.raw.push_str(delta);
        draft.dirty |= !delta.is_empty();
    }

    pub(super) fn close(&mut self, index: u64, ui: &mut dyn Ui) {
        if let Some(draft) = self.calls.get_mut(&index) {
            draft.closed = true;
            if !draft.shown.is_empty() {
                ui.edit_preview(index, &draft.id, "");
                draft.shown.clear();
            }
        }
    }

    pub(super) fn clear(&mut self, ui: &mut dyn Ui) {
        for (index, draft) in std::mem::take(&mut self.calls) {
            if !draft.shown.is_empty() {
                ui.edit_preview(index, &draft.id, "");
            }
        }
        // Retire the result but keep its slot occupied across provider retries.
        if let Some(Planner { index, .. }) = &mut self.worker {
            *index = None;
        }
    }

    pub(super) fn poll<'env>(
        &mut self,
        scope: &'scope thread::Scope<'scope, 'env>,
        policy: &'scope Policy,
        sent: &'scope [Value],
        cancelled: &Arc<AtomicBool>,
        ui: &mut dyn Ui,
    ) {
        if let Some(Planner { handle, .. }) = &self.worker
            && !handle.is_finished()
        {
            return;
        }
        if let Some(Planner {
            index: Some(index),
            handle,
        }) = self.worker.take()
            && let Some(draft) = self.calls.get_mut(&index)
            && !draft.closed
        {
            let text = handle.join().ok().flatten().unwrap_or_default();
            if draft.shown != text && !cancelled.load(Ordering::SeqCst) {
                ui.edit_preview(index, &draft.id, &text);
                draft.shown = text;
            }
        }
        if cancelled.load(Ordering::SeqCst) {
            return;
        }
        let Some((index, raw, id)) = self.sample(Instant::now()) else {
            return;
        };
        let cancelled = cancelled.clone();
        self.worker = thread::Builder::new()
            .name("dial-edit-preview".into())
            .spawn_scoped(scope, move || policy.preview(&raw, &id, sent, &cancelled))
            .ok()
            .map(|handle| Planner {
                index: Some(index),
                handle,
            });
    }

    fn sample(&mut self, now: Instant) -> Option<(u64, String, String)> {
        // Spend samples less frequently on long generations.
        let interval = INTERVAL * (1 << (self.samples / 16));
        if self.samples >= MAX_SNAPSHOTS
            || self.last.is_some_and(|t| now.duration_since(t) < interval)
        {
            return None;
        }
        let (&index, draft) = self
            .calls
            .iter_mut()
            .find(|(_, d)| d.dirty && !d.closed && !d.id.is_empty())?;
        draft.dirty = false;
        self.last = Some(now);
        self.samples += 1;
        Some((index, draft.raw.clone(), draft.id.clone()))
    }
}

#[cfg(test)]
mod tests;
