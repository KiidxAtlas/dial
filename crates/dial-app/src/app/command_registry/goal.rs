//! Parse the interactive terminal's `/goal` command forms.
use super::split_invocation;
use crate::agent::modes::goal::Edit;
use std::num::NonZeroU64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum Command<'a> {
    Show,
    Edit(Edit<'a>),
    Budget {
        tokens: Option<NonZeroU64>,
        raw: &'a str,
    },
    Contract(&'a str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum Error {
    Usage,
    InvalidBudget,
    MissingIdea,
    MissingTask,
}

impl Error {
    pub(in crate::app) fn message(self, usage: &'static str) -> &'static str {
        match self {
            Self::Usage => usage,
            Self::InvalidBudget => "Goal budget must be a positive integer or `off`.",
            Self::MissingIdea => "Usage: /goal guided <idea>",
            Self::MissingTask => "Usage: /goal contract <task>",
        }
    }
}

pub(in crate::app) fn parse(args: &str) -> Result<Command<'_>, Error> {
    let (word, rest) = split_invocation(args);
    let set = |objective| {
        Command::Edit(Edit::Set {
            objective,
            token_budget: None,
        })
    };
    Ok(match word.to_ascii_lowercase().as_str() {
        "" | "show" => Command::Show,
        "pause" => Command::Edit(Edit::Pause),
        "resume" => Command::Edit(Edit::Resume),
        "drop" => Command::Edit(Edit::Drop),
        "budget" if rest.is_empty() => return Err(Error::Usage),
        "budget" => Command::Budget {
            tokens: if rest.eq_ignore_ascii_case("off") {
                None
            } else {
                Some(
                    rest.parse::<NonZeroU64>()
                        .map_err(|_| Error::InvalidBudget)?,
                )
            },
            raw: rest,
        },
        "set" if rest.is_empty() => return Err(Error::Usage),
        "set" => set(rest),
        "guided" if rest.is_empty() => return Err(Error::MissingIdea),
        "guided" => Command::Edit(Edit::Guided(rest)),
        "contract" if rest.is_empty() => return Err(Error::MissingTask),
        "contract" => Command::Contract(rest),
        _ => set(args),
    })
}

#[cfg(test)]
mod tests;
