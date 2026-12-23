//! The commit-message prompt. Text before `<!-- USER -->` is the system prompt and is not rendered;
//! the rest is a Handlebars-style template rendered by [`crate::runtime::template`].

use serde_json::Value;

const TEMPLATE: &str = include_str!("prompts/commit.md");
const USER_SEPARATOR: &str = "<!-- USER -->";

/// System and user halves of the rendered prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RenderedPrompt {
    pub(crate) system: String,
    pub(crate) user: String,
}

/// Render the commit prompt. Missing or empty values drop their section.
pub(crate) fn render_commit_prompt(values: &Value) -> RenderedPrompt {
    let (system, user) = TEMPLATE
        .split_once(USER_SEPARATOR)
        .expect("embedded commit prompt has a user half");
    let user = crate::runtime::template::render_raw(user, values)
        .expect("embedded commit prompt is well-formed");
    RenderedPrompt {
        system: system.trim().to_owned(),
        user: crate::runtime::template::format_commit(&user)
            .trim()
            .to_owned(),
    }
}

#[cfg(test)]
mod tests;
