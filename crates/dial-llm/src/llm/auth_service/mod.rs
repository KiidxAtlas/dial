//! Frontend-neutral dispatch for subscription and registered OAuth flows.
//! Bind the credential directory once so a confirmation and its write refer to the same store.
use super::{anthropic_oauth, chatgpt, oauth};
use crate::config::paths::subscription_auth_dir;
use anyhow::{Context, Result, bail, ensure};
use std::path::{Path, PathBuf};
use std::sync::{Arc, atomic::AtomicBool};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Anthropic,
    OpenAi,
    OAuth(&'static str),
}

/// Only interactive commands accept aliases; wire requests use advertised provider IDs.
pub fn resolve_target(raw: &str) -> Result<Target> {
    match raw.trim() {
        "claude" => Ok(Target::Anthropic),
        "chatgpt" | "codex" | "openai-codex" => Ok(Target::OpenAi),
        id => Target::canonical(id).with_context(|| {
            let ids = ["anthropic", "openai"]
                .into_iter()
                .chain(oauth::flows().map(|flow| flow.id))
                .collect::<Vec<_>>();
            let near = dial_core::suggest::closest(id, ids.iter().copied(), 3)
                .map(|near| format!("; did you mean {near:?}?"))
                .unwrap_or_default();
            format!(
                "unknown sign-in provider {id:?}{near}\nKnown providers:\n  {}",
                ids.join("\n  ")
            )
        }),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderRow {
    pub provider: &'static str,
    pub name: &'static str,
    pub signed_in: bool,
    pub identity: Option<String>,
    pub needs_terminal: bool,
}

impl Target {
    pub fn canonical(id: &str) -> Option<Self> {
        match id {
            "anthropic" => Some(Self::Anthropic),
            "openai" => Some(Self::OpenAi),
            _ => oauth::flow(id).map(|flow| Self::OAuth(flow.id)),
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::Anthropic => "anthropic",
            Self::OpenAi => "openai",
            Self::OAuth(id) => id,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Anthropic => "Claude subscription",
            Self::OpenAi => "ChatGPT subscription",
            Self::OAuth(id) => oauth::flow(id).map_or(id, |flow| flow.name),
        }
    }

    pub fn bind(self, user_dir: &Path) -> Result<Provider> {
        let dir = match self {
            Self::Anthropic | Self::OpenAi => subscription_auth_dir(user_dir)?,
            Self::OAuth(_) => user_dir.to_owned(),
        };
        Ok(Provider { target: self, dir })
    }
}

/// Local status only. A bad subscription override must not hide unrelated providers.
pub fn list_providers(user_dir: &Path) -> Vec<ProviderRow> {
    let dir = subscription_auth_dir(user_dir).ok();
    let subscription = |target: Target, signed_in| ProviderRow {
        provider: target.id(),
        name: target.name(),
        signed_in,
        identity: None,
        needs_terminal: false,
    };
    let mut rows = vec![
        subscription(
            Target::Anthropic,
            dir.as_deref().is_some_and(anthropic_oauth::signed_in),
        ),
        subscription(
            Target::OpenAi,
            dir.as_deref()
                .is_some_and(|dir| chatgpt::resolve_account(dir, None).is_ok()),
        ),
    ];
    rows.extend(oauth::flows().map(|flow| ProviderRow {
        provider: flow.id,
        name: flow.name,
        signed_in: oauth::signed_in(user_dir, flow.id),
        identity: oauth::identity(user_dir, flow.id),
        needs_terminal: flow.needs_terminal,
    }));
    rows
}

#[derive(Debug)]
pub struct Provider {
    target: Target,
    dir: PathBuf,
}

#[derive(Debug, Clone, Copy)]
pub enum Logout<'a> {
    /// Forget every local registration without requesting remote revocation.
    AllLocal,
    /// Sign out the active ChatGPT account only, attempting revocation.
    ActiveChatGpt,
    /// Remove exactly one registration by stable key.
    Account(&'a str),
}

impl Provider {
    pub fn directory(&self) -> &Path {
        &self.dir
    }

    pub fn login(&self, account: Option<&str>, login: oauth::Login<'_>) -> Result<String> {
        ensure!(
            account.is_none() || self.target == Target::OpenAi,
            "exact-account sign-in is available only for ChatGPT"
        );
        match self.target {
            Target::Anthropic => anthropic_oauth::login(&self.dir, &login),
            Target::OpenAi => chatgpt::login(&self.dir, account, &login),
            Target::OAuth(id) => oauth::login(&self.dir, id, login.ui, login.cancel),
        }
    }

    pub fn accounts(&self) -> Result<Vec<oauth::AccountSummary>> {
        match self.target {
            Target::Anthropic => bail!("Claude has no multi-account picker"),
            Target::OAuth(id) => oauth::list_accounts(&self.dir, id),
            Target::OpenAi => Ok(chatgpt::accounts(&self.dir)?
                .into_iter()
                .map(|row| oauth::AccountSummary {
                    key: row.client_id,
                    label: if row.signed_in {
                        row.label
                    } else {
                        format!("{} (signed out)", row.label)
                    },
                    active: row.active,
                    cooling: false,
                })
                .collect()),
        }
    }

    pub fn select(&self, key: &str) -> Result<String> {
        match self.target {
            Target::Anthropic => bail!("Claude has no multi-account picker"),
            Target::OAuth(id) => oauth::select_account(&self.dir, id, key),
            Target::OpenAi => {
                chatgpt::select_account(&self.dir, key)?;
                Ok("ChatGPT account selected".into())
            }
        }
    }

    pub fn logout(&self, scope: Logout<'_>) -> Result<String> {
        self.logout_cancellable(scope, Arc::new(AtomicBool::new(false)))
    }

    pub fn logout_cancellable(&self, scope: Logout<'_>, cancel: Arc<AtomicBool>) -> Result<String> {
        let dir = &self.dir;
        match (self.target, scope) {
            (Target::Anthropic, Logout::AllLocal) => anthropic_oauth::sign_out(dir),
            (Target::OAuth(id), Logout::AllLocal) => oauth::sign_out(dir, id),
            (Target::OAuth(id), Logout::Account(key)) => oauth::sign_out_account(dir, id, key),
            (Target::OpenAi, Logout::AllLocal) => {
                chatgpt::forget_accounts(dir)?;
                Ok("Forgot all local ChatGPT accounts; remote grants were not revoked.".into())
            }
            (Target::OpenAi, Logout::ActiveChatGpt) => {
                let key = chatgpt::resolve_account(dir, None)?;
                chatgpt::sign_out(dir, &key, cancel)
            }
            (Target::OpenAi, Logout::Account(key)) => chatgpt::sign_out(dir, key, cancel),
            _ => bail!("unsupported logout scope for {}", self.target.id()),
        }
    }
}

#[cfg(test)]
mod tests;
