//! Standalone provider account and credential administration; never starts a session.

mod keys;

use super::login::{self, Target};
use crate::args::{AccountCommand, AuthCommand};
use anyhow::{Result, bail, ensure};
use dial::config::paths::{Layout, subscription_auth_dir};
use dial::llm::{
    anthropic_oauth, chatgpt,
    oauth::{self, AccountSummary},
};
use std::fmt::Write as _;
use std::io::{self, BufRead, IsTerminal, Write};
use std::path::Path;
use std::sync::{Arc, atomic::AtomicBool};

pub(crate) fn run(layout: &Layout, action: &AuthCommand) -> Result<()> {
    match action {
        AuthCommand::Accounts { provider, action } => {
            accounts(&layout.user_dir, provider, action.as_ref())
        }
        AuthCommand::Logout { provider } => sign_out(&layout.user_dir, provider),
        AuthCommand::Key { action } => keys::run(layout, action),
    }
}

fn require_interactive() -> Result<()> {
    ensure!(
        io::stdin().is_terminal() && io::stdout().is_terminal() && io::stderr().is_terminal(),
        "provider administration requires an interactive terminal"
    );
    Ok(())
}

fn confirm(prompt: &str, input: &mut impl BufRead, output: &mut impl Write) -> Result<bool> {
    write!(output, "{prompt} Type yes to confirm: ")?;
    output.flush()?;
    let mut line = String::new();
    input.read_line(&mut line)?;
    Ok(line.trim() == "yes")
}

fn choose_index(
    prompt: &str,
    len: usize,
    input: &mut impl BufRead,
    output: &mut impl Write,
) -> Result<Option<usize>> {
    write!(output, "{prompt} (Enter cancels): ")?;
    output.flush()?;
    let mut line = String::new();
    input.read_line(&mut line)?;
    Ok(line
        .trim()
        .parse::<usize>()
        .ok()
        .and_then(|n| n.checked_sub(1))
        .filter(|i| *i < len))
}

fn sign_out(user_dir: &Path, provider: &str) -> Result<()> {
    require_interactive()?;
    let target = login::resolve_target(provider)?;
    let (name, dir) = match target {
        Target::Anthropic => ("Claude subscription", subscription_auth_dir(user_dir)?),
        Target::OpenAi => ("ChatGPT subscription", subscription_auth_dir(user_dir)?),
        Target::OAuth(id) => (
            oauth::flow(id).expect("resolved provider").name,
            user_dir.to_owned(),
        ),
    };
    let prompt = format!(
        "Remove ALL saved {name} sign-ins in {}? API keys are unchanged. This does not request remote revocation.",
        clean(&dir.display().to_string())
    );
    if !confirm(&prompt, &mut io::stdin().lock(), &mut io::stdout().lock())? {
        println!("No sign-in changed.");
        return Ok(());
    }
    let message = match target {
        Target::Anthropic => anthropic_oauth::sign_out(&dir)?,
        Target::OpenAi => {
            chatgpt::forget_accounts(&dir)?;
            "Forgot all local ChatGPT accounts; remote grants were not revoked.".to_owned()
        }
        Target::OAuth(id) => oauth::sign_out(&dir, id)?,
    };
    println!("{}", clean(&message));
    Ok(())
}

fn accounts(user_dir: &Path, provider: &str, action: Option<&AccountCommand>) -> Result<()> {
    let (provider, dir, subscription) = match login::resolve_target(provider)? {
        Target::OpenAi => ("openai", subscription_auth_dir(user_dir)?, true),
        Target::OAuth(id) => (id, user_dir.to_owned(), false),
        Target::Anthropic => bail!(
            "Claude has no multi-account picker; use `dial login anthropic` or `dial auth logout anthropic`"
        ),
    };
    match action {
        None | Some(AccountCommand::List { .. }) => {
            let accounts = list_accounts(&dir, provider, subscription)?;
            print_list(
                provider,
                &accounts,
                matches!(action, Some(AccountCommand::List { json: true })),
            )
        }
        Some(AccountCommand::Select { key }) => {
            change(&dir, provider, key, subscription, AccountMode::Select)
        }
        Some(AccountCommand::Remove { key }) => {
            change(&dir, provider, key, subscription, AccountMode::Remove)
        }
        Some(AccountCommand::Choose { .. } | AccountCommand::Reauthenticate) => {
            require_interactive()?;
            let mode = match action {
                Some(AccountCommand::Choose { remove: true }) => AccountMode::Remove,
                Some(AccountCommand::Reauthenticate) => {
                    ensure!(
                        subscription,
                        "exact-account sign-in is available only for ChatGPT"
                    );
                    AccountMode::Reauthenticate
                }
                _ => AccountMode::Select,
            };
            let accounts = list_accounts(&dir, provider, subscription)?;
            println!("Store: {}", clean(&dir.display().to_string()));
            let account = review_account(
                &accounts,
                mode,
                &mut io::stdin().lock(),
                &mut io::stdout().lock(),
            )?;
            if let Some(account) = account {
                change(&dir, provider, &account.key, subscription, mode)
            } else {
                println!("No account changed.");
                Ok(())
            }
        }
    }
}

fn list_accounts(dir: &Path, provider: &str, subscription: bool) -> Result<Vec<AccountSummary>> {
    if !subscription {
        return oauth::list_accounts(dir, provider);
    }
    Ok(chatgpt::accounts(dir)?
        .into_iter()
        .map(|row| AccountSummary {
            key: row.client_id,
            label: if row.signed_in {
                row.label
            } else {
                format!("{} (signed out)", row.label)
            },
            active: row.active,
            cooling: false,
        })
        .collect())
}

#[derive(Clone, Copy)]
enum AccountMode {
    Select,
    Remove,
    Reauthenticate,
}

fn change(
    dir: &Path,
    provider: &str,
    key: &str,
    subscription: bool,
    mode: AccountMode,
) -> Result<()> {
    let message = match (subscription, mode) {
        (true, AccountMode::Select) => {
            chatgpt::select_account(dir, key)?;
            "ChatGPT account selected".to_owned()
        }
        (true, AccountMode::Remove) => {
            chatgpt::sign_out(dir, key, Arc::new(AtomicBool::new(false)))?
        }
        (true, AccountMode::Reauthenticate) => login::login_chatgpt(dir, Some(key))?,
        (false, AccountMode::Select) => oauth::select_account(dir, provider, key)?,
        (false, AccountMode::Remove) => oauth::sign_out_account(dir, provider, key)?,
        (false, AccountMode::Reauthenticate) => {
            bail!("exact-account sign-in is available only for ChatGPT")
        }
    };
    println!("{}", clean(&message));
    Ok(())
}

fn review_account<'a>(
    accounts: &'a [AccountSummary],
    mode: AccountMode,
    input: &mut impl BufRead,
    output: &mut impl Write,
) -> Result<Option<&'a AccountSummary>> {
    if accounts.is_empty() {
        writeln!(output, "No stored accounts.")?;
        return Ok(None);
    }
    for (i, account) in accounts.iter().enumerate() {
        let active = if account.active { " (active)" } else { "" };
        writeln!(
            output,
            "{}. {}  {}{active}",
            i + 1,
            clean(&account.label),
            clean(&account.key)
        )?;
    }
    let verb = match mode {
        AccountMode::Select => "Select",
        AccountMode::Remove => "Remove",
        AccountMode::Reauthenticate => "Sign in again as",
    };
    let Some(index) = choose_index(
        &format!("{verb} account number"),
        accounts.len(),
        input,
        output,
    )?
    else {
        return Ok(None);
    };
    let account = &accounts[index];
    let prompt = format!(
        "{verb} {} [{}]?",
        clean(&account.label),
        clean(&account.key)
    );
    Ok(confirm(&prompt, input, output)?.then_some(account))
}

fn print_list(provider: &str, accounts: &[AccountSummary], json: bool) -> Result<()> {
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&json_view(provider, accounts))?
        );
    } else {
        print!("{}", render(provider, accounts));
    }
    Ok(())
}

fn json_view(provider: &str, accounts: &[AccountSummary]) -> serde_json::Value {
    let accounts: Vec<serde_json::Value> = accounts
        .iter()
        .map(|account| {
            serde_json::json!({
                "key": account.key,
                "label": account.label,
                "active": account.active,
                "cooling": account.cooling,
            })
        })
        .collect();
    serde_json::json!({ "provider": provider, "accounts": accounts })
}

/// One line per account: `*` marks the active one, cooling accounts are noted. Keys and labels
/// come from stored sign-ins (emails, account ids), so control characters are replaced to keep
/// each account on one line.
pub(crate) fn render(provider: &str, accounts: &[AccountSummary]) -> String {
    if accounts.is_empty() {
        return format!("no stored {} accounts\n", clean(provider));
    }
    let mut out = String::new();
    for account in accounts {
        let marker = if account.active { "*" } else { " " };
        let cooling = if account.cooling {
            "  (cooling down)"
        } else {
            ""
        };
        let _ = writeln!(
            out,
            "{marker} {}  {}{cooling}",
            clean(&account.key),
            clean(&account.label)
        );
    }
    out
}

fn clean(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

#[cfg(test)]
mod tests;
