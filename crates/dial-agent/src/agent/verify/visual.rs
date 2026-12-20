//! Bounded prompts for useful visual evidence; pixels are observations, not proof of correctness.
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashSet},
    path::Path,
};

pub type Revision = super::evidence::Revision;

/// The prompt with compound identifiers (`dial-ui`, `src/ui/mod.rs`, `ui::state`) replaced by a
/// neutral placeholder, so their parts do not count as standalone words. Line structure and
/// indentation are kept for the prose filter.
fn without_compound_identifiers(prompt: &str) -> String {
    prompt
        .split_inclusive(char::is_whitespace)
        .map(|piece| {
            let token = piece.trim_end();
            let core = token.trim_matches(|c: char| !(c.is_alphanumeric() || c == '_'));
            if core.contains(['-', '/', '.', ':']) {
                format!("_{}", &piece[token.len()..])
            } else {
                piece.to_owned()
            }
        })
        .collect()
}

/// `in_type`: the turn belongs to a Type conversation, where appearance words are design requests.
pub fn useful(prompt: &str, in_type: bool) -> bool {
    let words: HashSet<String> = dial_core::prose::words(prompt).collect();
    let any = |terms: &[&str]| terms.iter().any(|term| words.contains(*term));
    // UI subjects and edit verbs count only as standalone words: crate names and paths such as
    // `dial-ui` or `ui/fix.rs` are not requests for visual work.
    let plain = without_compound_identifiers(prompt);
    let standalone: HashSet<String> = dial_core::prose::words(&plain).collect();
    let any_standalone = |terms: &[&str]| terms.iter().any(|term| standalone.contains(*term));
    // Words that describe how something looks, not merely that it changes.
    const APPEARANCE: &[&str] = &[
        "design",
        "look",
        "looks",
        "overlap",
        "spacing",
        "color",
        "alignment",
        "render",
        "layout",
    ];
    any(&["screenshot", "visually", "appearance"])
        || (words.contains("visual") && any(&["inspect", "inspection", "verify", "verification"]))
        || (in_type
            && (any_standalone(&["redesign", "restyle"])
                || (any_standalone(APPEARANCE)
                    && any_standalone(&["better", "fix", "change", "improve", "bad", "broken"]))))
        || (any_standalone(&[
            "website", "webpage", "frontend", "ui", "css", "layout", "button", "image", "picture",
            "photo",
        ]) && (any_standalone(&["fix", "edit", "change", "build", "create", "inspect", "compare"])
            || any(APPEARANCE))
            && !any(&["docker", "container"]))
        // "page" is also pagination ("page size", `page_count`), so it needs an appearance word.
        || (words.contains("page") && any(APPEARANCE))
}

fn rendered_file(path: &Path) -> bool {
    let name = path.file_name().and_then(|p| p.to_str()).unwrap_or("");
    if name.contains(".test.") || name.contains(".spec.") {
        return false;
    }
    matches!(
        path.extension().and_then(|p| p.to_str()),
        Some("html" | "htm" | "css" | "scss" | "sass" | "less" | "jsx" | "tsx" | "vue" | "svelte")
    )
}
pub use crate::agent::prompts::recovery::INITIAL_GUIDANCE;

#[derive(Default)]
pub struct Review {
    required: bool,
    render_required: bool,
    rendered_pixels: Vec<(Revision, Option<String>)>,
    image_pixels: Option<Revision>,
    pending_rendered: Vec<(Revision, Option<String>)>,
    pending_image: Option<Revision>,
    // Type storage is independent of workspace revisions. A new write to the same Type
    // discards even a capture awaiting delivery; unrelated Types keep their own evidence.
    types_changed: bool,
    unchecked_types: BTreeMap<String, Option<(String, String)>>,
}

impl Review {
    pub fn new(prompt: &str, in_type: bool) -> Self {
        Self {
            required: useful(prompt, in_type),
            ..Self::default()
        }
    }

    pub fn type_result(&mut self, call: &crate::llm::ToolCall, text: &str, images: &Value) {
        let Some(tool) = call.name.strip_prefix("mcp__dial_desktop__types_") else {
            return;
        };
        let args = &call.arguments;
        // Prefer Desktop's stable receipt across renames. Older servers only have the
        // request selector; never guess equivalence between two different names.
        let id = text
            .lines()
            .next()
            .and_then(|line| line.strip_prefix("[Dial Type ID: ")?.strip_suffix(']'))
            .filter(|id| !id.is_empty())
            .or_else(|| args["type"].as_str())
            .or_else(|| args["blueprint"]["name"].as_str())
            .or_else(|| args["name"].as_str())
            .unwrap_or_default();
        match tool {
            "screenshot" => {
                if !id.is_empty()
                    && let Some(pending) = self.unchecked_types.get_mut(id)
                    && let Some(hash) = images[0]["sha256"].as_str()
                {
                    *pending = Some((call.id.clone(), hash.to_owned()));
                }
            }
            "state" if args.get("state").is_none() => {}
            "create" | "update" | "edit" | "add_item" | "update_item" | "remove_item" | "state" => {
                self.types_changed = true;
                self.unchecked_types.insert(id.to_owned(), None);
            }
            _ => {}
        }
    }

    /// A successful request can still have omitted an image through compaction or fallback.
    pub fn delivered_types(&mut self, messages: &[Value]) {
        self.unchecked_types.retain(|_, pending| {
            let Some((call, hash)) = pending.as_ref() else {
                return true;
            };
            !messages.iter().rev().any(|message| {
                message["tool_call_id"].as_str() == Some(call.as_str())
                    && message["dial_images"].as_array().is_some_and(|images| {
                        images.iter().any(|image| {
                            image["sha256"].as_str() == Some(hash.as_str())
                                && crate::llm::images::verified_pixels(image).is_ok()
                        })
                    })
            })
        });
    }

    pub fn needs_type_review(&self) -> bool {
        !self.unchecked_types.is_empty()
    }

    pub fn type_gap(&self) -> Option<String> {
        self.needs_type_review().then(|| {
            let ids = self.unchecked_types.keys().take(8)
                .filter(|id| !id.is_empty() && id.len() <= 80 && id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_')))
                .map(String::as_str)
                .collect::<Vec<_>>().join(", ");
            let targets = if ids.is_empty() { String::new() } else { format!(" ({ids})") };
            format!("Visual inspection missing after the latest save for {} Type(s){targets}. \
                Load mcp__dial_desktop__types_screenshot and inspect each updated Type before finishing; \
                use mcp__dial_desktop__types_open if needed, not computer use. \
                If pixels are unavailable, report the blocker.", self.unchecked_types.len())
        })
    }

    pub fn require_rendered(&mut self) {
        self.required = true;
        self.render_required = true;
    }

    pub fn rendered_observed(&self, revision: Revision) -> bool {
        self.rendered_pixels
            .iter()
            .any(|(seen, _)| *seen == revision)
    }

    pub fn rendered_target_observed(&self, revision: Revision, target: &str) -> bool {
        !target.is_empty()
            && self
                .rendered_pixels
                .iter()
                .any(|(seen, locator)| *seen == revision && locator.as_deref() == Some(target))
    }

    pub fn changed(&mut self, path: &Path) {
        if rendered_file(path) {
            self.required = true;
            self.render_required = true;
        }
    }

    /// User-supplied/source images never establish rendered-target evidence.
    pub fn user_image(&mut self, revision: Revision) {
        self.pending_image = Some(revision);
    }

    pub fn capture_output(
        &mut self,
        output: &crate::runtime::tool_output::ToolOutput,
        revision: Revision,
        images: &serde_json::Value,
    ) {
        if output.is_error {
            return;
        }
        for image in images.as_array().into_iter().flatten() {
            let Ok((bytes, media_type)) = crate::llm::images::verified_bytes(image) else {
                continue;
            };
            self.pending_image = Some(revision);
            for capture in &output.execution.captures {
                if capture.matches(&bytes, media_type) {
                    let observed = (revision, capture.target.clone());
                    if !self.pending_rendered.contains(&observed) {
                        self.pending_rendered.push(observed);
                    }
                }
            }
        }
    }

    #[cfg(test)]
    pub fn captured(&mut self, revision: Revision, rendered: bool) {
        self.user_image(revision);
        if rendered {
            self.pending_rendered.push((revision, None));
        }
    }

    /// Count a capture only after a subsequent model request succeeds, not in the same tool batch.
    pub fn delivered(&mut self) {
        if let Some(revision) = self.pending_image.take() {
            self.image_pixels = Some(revision);
        }
        if !self.pending_rendered.is_empty() {
            let latest = self.pending_rendered.last().unwrap().0;
            self.rendered_pixels
                .retain(|(revision, _)| *revision == latest);
            for observed in self
                .pending_rendered
                .drain(..)
                .filter(|(revision, _)| *revision == latest)
            {
                if !self.rendered_pixels.contains(&observed) {
                    self.rendered_pixels.push(observed);
                }
            }
        }
    }

    fn missing(&self, revision: Revision) -> bool {
        self.needs_type_review()
            || self.required
                && if self.render_required {
                    !self.rendered_observed(revision)
                } else {
                    self.image_pixels != Some(revision)
                }
    }

    /// Evidence is delivered pixels for the latest effect revision, not a correctness verdict.
    pub fn status(&self, revision: Revision) -> &'static str {
        if !self.required && !self.types_changed {
            "not_required"
        } else if self.missing(revision) {
            "missing"
        } else {
            "observed"
        }
    }

    pub fn summary(&self, text: String, revision: Revision) -> String {
        if self.missing(revision) {
            if text.trim().is_empty() {
                "Visual inspection was not completed for the latest result.".to_owned()
            } else {
                format!("{text}\n\nVisual inspection was not completed for the latest result.")
            }
        } else {
            text
        }
    }
}

#[cfg(test)]
mod tests;
