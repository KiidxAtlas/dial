//! Offers to fix a failure, when a person is there to answer.

use dial::cli::out;
use dial::config::{NO_MODEL, paths::Layout};
use dial::llm::{catalog::MissingCredential, oauth};

/// What to do when the person says yes.
#[derive(Debug, PartialEq, Eq)]
enum Fix {
    /// Run `dial` with these arguments.
    Run(Vec<String>),
    /// Save a key for this endpoint URL.
    SaveKey(String),
}

/// The question and fix for an error's text. Engine errors reach print mode as text, so each is
/// recognised by the wording its owner exports.
fn offer_for(error: &str) -> Option<(&'static str, Fix)> {
    if let Some(provider) = oauth::sign_in_needed(error) {
        let args = vec!["login".to_owned(), provider.to_owned()];
        Some(("Sign in now?", Fix::Run(args)))
    } else if let Some(endpoint) = MissingCredential::endpoint_in(error) {
        Some(("Save an API key now?", Fix::SaveKey(endpoint.to_owned())))
    } else if error.contains(NO_MODEL) {
        Some(("Open Dial to choose a model now?", Fix::Run(Vec::new())))
    } else {
        None
    }
}

fn apply(fix: &Fix) -> anyhow::Result<bool> {
    match fix {
        Fix::Run(args) => Ok(std::process::Command::new(std::env::current_exe()?)
            .args(args)
            .status()?
            .success()),
        Fix::SaveKey(endpoint) => {
            let layout = Layout::discover(&std::env::current_dir()?)?;
            crate::cmd::auth::set_key(&layout, endpoint)?;
            Ok(true)
        }
    }
}

/// Asks to fix `error` and runs the fix. The failed command is not run again: a request may already
/// have changed files by the time a sign-in expires. Without a terminal nothing is asked.
pub(crate) fn offer(error: &str) {
    use std::io::IsTerminal;
    let Some((question, fix)) = offer_for(error) else {
        return;
    };
    if !out::can_ask() || !std::io::stdout().is_terminal() {
        return;
    }
    if !out::confirm(question, false).unwrap_or(false) {
        return;
    }
    match apply(&fix) {
        // A fix also succeeds when the person cancels it, so this does not claim a repair.
        Ok(true) => eprintln!("Once that is set up, run your command again."),
        Ok(false) => {}
        Err(error) => eprintln!("error: {error:#}"),
    }
}

#[cfg(test)]
mod tests;
