//! Headless slash-command & palette index over `dial_protocol::CommandDescriptor`.
//!
//! Filters and ranks commands against the client's live turn/session/git context so TUI, Desktop,
//! and future Mobile frontends share identical availability and matching rules.

use dial_protocol::{CommandAvailability, CommandDescriptor};

#[cfg(test)]
mod tests;

/// Live client context used to evaluate command availability without filesystem I/O.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LiveCommandContext {
    pub has_git: Option<bool>,
    pub turn_running: bool,
    pub has_session: bool,
}

/// One matched command entry together with its live availability status.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandMatch<'a> {
    pub descriptor: &'a CommandDescriptor,
    pub unavailable_reason: Option<&'static str>,
}

/// Searchable, context-aware index over wire `CommandDescriptor` entries.
#[derive(Debug, Clone, Default)]
pub struct CommandIndex {
    commands: Vec<CommandDescriptor>,
}

impl CommandIndex {
    pub fn new(commands: Vec<CommandDescriptor>) -> Self {
        Self { commands }
    }

    pub fn commands(&self) -> &[CommandDescriptor] {
        &self.commands
    }

    /// Evaluates why `descriptor` cannot run right now under `ctx`, if at all.
    pub fn unavailable_reason(
        descriptor: &CommandDescriptor,
        ctx: LiveCommandContext,
    ) -> Option<&'static str> {
        match descriptor.availability {
            CommandAvailability::Always => None,
            CommandAvailability::NeedsGit if ctx.has_git == Some(false) => {
                Some("needs a git repository")
            }
            CommandAvailability::NeedsIdle if ctx.turn_running => {
                Some("needs an idle session; finish or cancel the current turn")
            }
            CommandAvailability::NeedsSession if !ctx.has_session => {
                Some("needs an active session")
            }
            _ => None,
        }
    }

    /// Filters and ranks commands for a `/` or palette `query`.
    /// Empty query returns visible everyday commands (excluding expert workflows).
    /// Non-empty query matches name, aliases, description, and category, preferring prefix hits.
    pub fn search(&self, query: &str, ctx: LiveCommandContext) -> Vec<CommandMatch<'_>> {
        let q = query.trim().trim_start_matches('/').to_ascii_lowercase();
        let mut ranked: Vec<(u8, usize, CommandMatch<'_>)> = Vec::new();
        for (idx, desc) in self.commands.iter().enumerate() {
            if !desc.visible {
                continue;
            }
            let score = if q.is_empty() {
                if !desc.everyday || desc.expert_workflow {
                    continue;
                }
                0
            } else {
                let name = desc.name.to_ascii_lowercase();
                if name == q {
                    0
                } else if name.starts_with(&q) {
                    1
                } else if desc
                    .aliases
                    .iter()
                    .any(|a| a.name.to_ascii_lowercase().starts_with(&q))
                {
                    2
                } else if name.contains(&q)
                    || desc.description.to_ascii_lowercase().contains(&q)
                    || desc.category.to_ascii_lowercase().contains(&q)
                {
                    3
                } else {
                    continue;
                }
            };
            ranked.push((
                score,
                idx,
                CommandMatch {
                    descriptor: desc,
                    unavailable_reason: Self::unavailable_reason(desc, ctx),
                },
            ));
        }
        ranked.sort_by_key(|(score, idx, _)| (*score, *idx));
        ranked.into_iter().map(|(_, _, m)| m).collect()
    }
}
