//! Result settlement steps with one meaning for the foreground and worker controllers: media
//! capture, command recovery advice, the model-visible body and the journaled result message.
//! Each controller keeps its own authority, persistence, UI and accounting around these steps.
use crate::agent::behavior::failure_guidance::{self, Capability, LaunchCapabilities};
use crate::agent::run::dispatch::{capture_output_image, result_budget::ResultBudget};
use crate::agent::workflow::efficiency;
use crate::agent::*;

/// Retain a result's pixels. Call this before the engine settles the call: a screenshot that
/// cannot be retained fails its own call, and accounting must see that failure. Native capture
/// receipts (`execution.captures`) come from the tool's owner and are never added here.
pub(in crate::agent) fn capture_image(
    workspace: &Workspace,
    call: &ToolCall,
    output: &mut ToolOutput,
) -> Option<Value> {
    match capture_output_image(workspace, call, output) {
        Ok(image) => image,
        Err(error) => {
            if matches!(call.name.as_str(), "browser" | "computer") {
                *output = ToolOutput::err(format!("retaining {} screenshot: {error:#}", call.name));
            } else if call.name == "session_search"
                && call.arguments["view"] == "layers"
                && call.arguments["format"] == "image"
            {
                *output = ToolOutput::err(format!(
                    "retaining Snapcompact view: {error:#}; use format:text"
                ));
            } else {
                // The text result stands on its own; only the attachment is lost.
                output
                    .text
                    .push_str(&format!("\n[Image attachment unavailable: {error:#}]"));
            }
            None
        }
    }
}

/// Append advice for a shell command that named a Dial tool, a missing program or a known
/// misuse, or that failed to launch as asked. `capability` and `launch` answer from the
/// caller's actual surface; advice grants nothing.
pub(in crate::agent) fn advise_command(
    workspace: &Workspace,
    config: &crate::config::types::Config,
    call: &ToolCall,
    output: &mut ToolOutput,
    capability: impl Fn(&str) -> Option<Capability>,
    launch: impl FnOnce() -> LaunchCapabilities,
) {
    if call.name == "bash"
        && let Some(advice) = failure_guidance::shell_tool_recovery(call, output, &capability)
            .or_else(|| {
                failure_guidance::missing_program_recovery(call, output, || {
                    failure_guidance::offered_eval_language(
                        capability("eval"),
                        workspace.root(),
                        config,
                    )
                })
            })
    {
        output.text.push_str(&advice);
    }
    if let Some(hint) = failure_guidance::command_shape_hint(call, output) {
        output.text.push_str(&hint);
    }
    if matches!(call.name.as_str(), "bash" | "bg")
        && let Some(advice) = failure_guidance::shell_launch_recovery(call, output, &launch())
    {
        output.text.push_str(&advice);
    }
}

/// Give the model short file handles in place of the paths in a successful result. Returns
/// whether the message now carries a separate model view.
pub(in crate::agent) fn label_files(
    workspace: &Workspace,
    call: &ToolCall,
    message: &mut Value,
) -> bool {
    let content = message["content"].as_str().unwrap_or("");
    let model = crate::agent::window::file_handles::model_result(workspace, call, content);
    let labeled = message["content"].as_str() != Some(model.as_str());
    if labeled {
        message["dial_model_content"] = json!(model);
    }
    labeled
}

/// What the model is shown for one result, and where the complete result is kept.
pub(in crate::agent) struct Presentation {
    pub body: String,
    pub artifact: Option<String>,
    pub limit: usize,
    pub compacted: bool,
    /// The body is the whole original result: not clipped, compacted, extended or a pointer.
    pub verbatim: bool,
    dropped: bool,
    retain_notice: Option<String>,
}

impl Presentation {
    /// `duplicate` stands for the result and is never replaced by a compacted copy of it.
    /// `preview_limit` receives whether the result failed or is incomplete, and whether the
    /// complete text was retained. `source` runs only for an original shell result, with the
    /// visible limit: after a failure its excerpt follows the output, and after a success it is
    /// the native read of the lines the command printed and takes the output's place.
    pub(in crate::agent) fn new(
        workspace: &Workspace,
        call: &ToolCall,
        output: &mut ToolOutput,
        duplicate: Option<String>,
        (budget, pending): (&ResultBudget, &[usize]),
        preview_limit: impl FnOnce(bool, bool) -> usize,
        source: impl FnOnce(&ToolOutput, usize) -> Option<String>,
    ) -> Self {
        let original = duplicate.is_none();
        let (artifact, retain_notice) = match workspace.artifacts().map(|s| s.retain(&output.text))
        {
            Some(Ok(uri)) => (Some(uri), None),
            Some(Err(error)) => (
                None,
                Some(format!(
                    "\n[Complete tool evidence could not be retained: {error:#}]"
                )),
            ),
            None => (None, None),
        };
        let retained = artifact.is_some();
        let failed_or_incomplete = output.is_error
            || (call.name == "bash"
                && output
                    .process_outcome()
                    .is_some_and(|p| p.exit_code != Some(0) || !p.output_complete));
        let limit = budget.limit(
            call,
            output,
            preview_limit(failed_or_incomplete, retained),
            retained,
            !original,
            pending,
        );
        let edit = efficiency::edit_result(&call.name, output, retained);
        let compact = original
            .then(|| efficiency::compact_command(call, output, artifact.as_deref()))
            .flatten();
        let (mut body, dropped) = efficiency::visible_result(
            compact
                .as_deref()
                .or(edit.as_deref())
                .unwrap_or(&output.text),
            limit,
            duplicate,
        );
        let dropped = dropped || edit.is_some() || compact.is_some();
        if original
            && call.name == "bash"
            && let Some(source) = source(output, limit)
        {
            if failed_or_incomplete {
                body.push_str("\n\n");
                body.push_str(&source);
            } else {
                body = source;
            }
        }
        let changed = body != output.text;
        if changed {
            output
                .execution
                .output
                .get_or_insert_with(Default::default)
                .mark_presentation_partial();
        }
        Self {
            verbatim: original && !dropped && !changed,
            body,
            artifact,
            limit,
            compacted: compact.is_some(),
            dropped,
            retain_notice,
        }
    }

    /// Link the complete result when the body does not already, or say it was not retained.
    pub(in crate::agent) fn link_evidence(&mut self) {
        if let Some(uri) = &self.artifact
            && !self.body.contains("[Complete tool evidence:")
        {
            efficiency::evidence_link(&mut self.body, uri, self.dropped);
        }
        if let Some(notice) = self.retain_notice.take() {
            self.body.push_str(&notice);
        }
    }

    /// The provider message for this body with its typed evidence and captured media.
    pub(in crate::agent) fn message(
        &self,
        call: &ToolCall,
        output: &ToolOutput,
        original: bool,
        image: Option<Value>,
    ) -> Value {
        let mut message = llm::tool_message(&call.id, &self.body);
        crate::tools::surface::outcome::annotate(&mut message, output);
        crate::agent::compact::snapcompact::views::mark(&mut message, call, output);
        message["dial_evidence"] = json!({"artifact":self.artifact,"is_error":output.is_error});
        message["is_error"] = json!(output.is_error);
        if call.name == "read" && !output.is_error && original {
            let mut observation = call.arguments.clone();
            if let Some(args) = observation.as_object_mut() {
                args.remove("i");
                args.remove("fresh");
            }
            if let Some(source) = read_source(output) {
                message["dial_evidence"]["source"] = source;
            }
            message["dial_evidence"]["observation"] = json!(observation.to_string());
        }
        if let Some(image) = image {
            message["dial_images"] = json!([image]);
        }
        let list = |key: &str| {
            output
                .data
                .as_ref()
                .and_then(|data| data[key].as_array())
                .filter(|items| !items.is_empty())
        };
        if let Some(media) = list("dial_media") {
            message["dial_media"] = json!(media);
        }
        if matches!(call.name.as_str(), "ask" | "eval")
            && let Some(images) = list("dial_images")
        {
            message["dial_images"] = json!(images);
        }
        if !output.is_error
            && crate::agent::workflow::exploration::TOOL_NAMES.contains(&call.name.as_str())
        {
            message["dial_exploration_result"] = json!(true);
        }
        message
    }
}

/// The one file and line range a plain `cat FILE`, `head FILE` or `sed -n 'A,Bp' FILE` prints:
/// path, first line and last line (`None` for the end of the file). Any other command, option or
/// call argument that could change what is printed returns `None`.
pub(in crate::agent) fn printed_range(
    workspace: &Workspace,
    call: &ToolCall,
) -> Option<(PathBuf, usize, Option<usize>)> {
    let arguments = call.arguments.as_object()?;
    if call.name != "bash"
        || arguments.iter().any(|(name, value)| {
            !matches!(
                name.as_str(),
                "command" | "cwd" | "timeout" | "idle_timeout" | "i"
            ) && !value.is_null()
                && value != false
        })
    {
        return None;
    }
    let words = crate::agent::safety::approval::shell_words(arguments.get("command")?.as_str()?)?;
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let count = |text: &str| text.parse::<usize>().ok().filter(|n| *n > 0);
    let (file, start, end) = match words.as_slice() {
        ["cat", file] => (file, 1, None),
        ["head", file] => (file, 1, Some(10)),
        ["head", "-n", lines, file] => (file, 1, Some(count(lines)?)),
        ["head", lines, file] => (file, 1, Some(count(lines.strip_prefix('-')?)?)),
        ["sed", "-n", script, file] => {
            let range = script.strip_suffix('p')?;
            let (start, end) = range.split_once(',').unwrap_or((range, range));
            let start = count(start)?;
            let end = match end {
                "$" => None,
                end => Some(count(end).filter(|end| *end >= start)?),
            };
            (file, start, end)
        }
        _ => return None,
    };
    if file.is_empty() || file.starts_with('-') {
        return None;
    }
    let base = match arguments.get("cwd").filter(|cwd| !cwd.is_null()) {
        Some(cwd) => workspace.root().join(cwd.as_str()?),
        None => workspace.root().to_path_buf(),
    };
    Some((base.join(file), start, end))
}

/// Exactly what a successful command printed, without Dial's own notes. `None` when the complete
/// text is not available.
pub(in crate::agent) fn printed_text(workspace: &Workspace, output: &ToolOutput) -> Option<String> {
    use crate::runtime::execution::Completeness;
    const MAX_PRINTED: u64 = 4 * 1024 * 1024;
    let process = output.process_outcome()?;
    if output.is_error || process.exit_code != Some(0) || !process.output_complete {
        return None;
    }
    let integrity = output.execution.output.as_ref()?;
    if integrity.capture != Completeness::Complete || integrity.retention != Completeness::Complete
    {
        return None;
    }
    if let Some(uri) = &integrity.artifact {
        return workspace
            .artifacts()?
            .read_text(uri, MAX_PRINTED)
            .ok()
            .flatten();
    }
    let printed = usize::try_from(integrity.original_bytes?).ok()?;
    (integrity.presentation == Completeness::Complete)
        .then(|| output.text.get(..printed).map(str::to_owned))
        .flatten()
}

/// Notes Dial placed after the exit status that still matter once the output is shown as a
/// native read: the tool hint and the link to the same text do not.
pub(in crate::agent) fn notes_after_exit(output: &ToolOutput) -> String {
    const EXIT: &str = "[exit code: 0]\n";
    let Some(at) = output.text.rfind(EXIT) else {
        return String::new();
    };
    output.text[at + EXIT.len()..]
        .lines()
        .filter(|line| {
            !line.is_empty()
                && !line.starts_with("[hint] ")
                && !line.starts_with("[complete output: ")
        })
        .map(|line| format!("{line}\n"))
        .collect()
}

/// The snapshot a normal anchored read actually observed, not the requested path.
fn read_source(output: &ToolOutput) -> Option<Value> {
    let sha = output.data.as_ref()?["read_coverage"]["source_sha256"].as_str()?;
    let (path, _) = output
        .text
        .lines()
        .next()?
        .strip_prefix('[')?
        .strip_suffix(']')?
        .rsplit_once('#')?;
    (path.len() <= 96 && !path.chars().any(char::is_control))
        .then(|| json!({"path":path,"sha":sha}))
}

/// Every image a `read` reported viewing, or every file `image_gen` just wrote, for a vision
/// model. `authorized` resolves references the caller may attach from outside the workspace.
pub(in crate::agent) fn attached_images(
    workspace: &Workspace,
    call: &ToolCall,
    output: &ToolOutput,
    authorized: impl Fn(&Path) -> Option<Value>,
    mut notice: impl FnMut(&str),
) -> Option<Value> {
    if output.is_error {
        return None;
    }
    let paths: Vec<PathBuf> = match call.name.as_str() {
        "read" => llm::images::read_receipt_images(&call.arguments, &output.text)
            .into_iter()
            .map(PathBuf::from)
            .collect(),
        crate::tools::net::image_gen::TOOL => {
            written_images(workspace, output, call.arguments["output"].as_str())
        }
        _ => return None,
    };
    let mut attached = Vec::new();
    for path in paths.iter().filter(|path| llm::images::is_image(path)) {
        let attachment = match authorized(path) {
            Some(image) => Ok(image),
            None => workspace
                .resolve(path.to_string_lossy().as_ref())
                .map_err(anyhow::Error::msg)
                .and_then(|absolute| {
                    let relative = absolute
                        .strip_prefix(workspace.root())
                        .context("image resolves outside the project")?;
                    llm::images::attachment(workspace.root(), relative)
                }),
        };
        match attachment {
            Ok(image) => attached.push(image),
            Err(error) => notice(&format!("Image attachment unavailable: {error:#}")),
        }
    }
    (!attached.is_empty()).then(|| json!(attached))
}

/// Workspace-relative files `image_gen` reported writing, in order; `requested` when the output
/// names none inside the workspace.
pub(in crate::agent) fn written_images(
    workspace: &Workspace,
    output: &ToolOutput,
    requested: Option<&str>,
) -> Vec<PathBuf> {
    let written: Vec<_> = output
        .execution
        .changed_paths
        .iter()
        .filter_map(|path| path.strip_prefix(workspace.root()).ok())
        .filter(|path| llm::images::is_image(path))
        .map(Path::to_path_buf)
        .collect();
    if written.is_empty() {
        requested.map(PathBuf::from).into_iter().collect()
    } else {
        written
    }
}

#[cfg(test)]
mod tests;
