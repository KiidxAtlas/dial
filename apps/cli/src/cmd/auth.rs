//! Standalone provider account and credential administration; never starts a session.

mod keys;

use super::login;
use crate::args::{AccountCommand, AuthCommand, KeyCommand};
use anyhow::{Result, bail, ensure};
use dial::cli::out::{self, Column, Fit, Role, Style};
use dial::config::paths::Layout;
use dial::llm::{
    auth_service::{Logout, Provider, Target, list_providers, resolve_target},
    oauth::AccountSummary,
};
use std::fmt::Write as _;
use std::io::{self, BufRead, IsTerminal, Write};
use std::path::Path;

pub(crate) fn run(layout: &Layout, action: &AuthCommand, yes: bool) -> Result<()> {
    match action {
        AuthCommand::Login { provider, json } => login::run(layout, provider.as_deref(), *json),
        AuthCommand::Accounts {
            provider: None,
            action: None,
            json,
        } => all_accounts(&layout.user_dir, *json),
        AuthCommand::Accounts {
            provider: None,
            action: Some(AccountCommand::List { json }),
            json: all_json,
        } => all_accounts(&layout.user_dir, *json || *all_json),
        AuthCommand::Accounts { provider: None, .. } => {
            bail!("name the provider, for example `dial auth accounts openai choose`")
        }
        AuthCommand::Accounts {
            provider: Some(provider),
            action,
            json,
        } => {
            let list = AccountCommand::List { json: true };
            let action = match action {
                None | Some(AccountCommand::List { .. }) if *json => Some(&list),
                action => action.as_ref(),
            };
            accounts(&layout.user_dir, provider, action)
        }
        AuthCommand::Logout { provider, dry_run } => {
            sign_out(&layout.user_dir, provider, *dry_run, yes)
        }
        AuthCommand::Key { action } => keys::run(layout, action, None),
    }
}

/// Asks for and saves the key of one endpoint, for an error that already names it.
pub(crate) fn set_key(layout: &Layout, endpoint: &str) -> Result<()> {
    keys::run(layout, &KeyCommand::Set, Some(endpoint))
}

fn require_interactive() -> Result<()> {
    ensure!(
        io::stdin().is_terminal() && io::stdout().is_terminal() && io::stderr().is_terminal(),
        "provider administration requires an interactive terminal"
    );
    Ok(())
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

fn sign_out(user_dir: &Path, provider: &str, dry_run: bool, yes: bool) -> Result<()> {
    let target = resolve_target(provider)?;
    let store = target.bind(user_dir)?;
    let name = target.name();
    let directory = clean(&store.directory().display().to_string());
    if dry_run {
        println!("Would remove all saved {name} sign-ins in {directory}. API keys are unchanged.");
        return Ok(());
    }
    let prompt = format!(
        "Remove ALL saved {name} sign-ins in {directory}? API keys are unchanged. This does not request remote revocation."
    );
    if !out::confirm(&prompt, yes)? {
        println!("No sign-in changed.");
        return Ok(());
    }
    let message = store.logout(Logout::AllLocal)?;
    println!("{}", clean(&message));
    Ok(())
}

/// Every signed-in provider with its accounts. Providers without an account picker show the one
/// identity they are signed in with.
fn all_accounts(user_dir: &Path, json: bool) -> Result<()> {
    let mut listed = Vec::new();
    let mut rows: Vec<[String; 4]> = Vec::new();
    for row in list_providers(user_dir)
        .into_iter()
        .filter(|row| row.signed_in)
    {
        let target = resolve_target(row.provider)?;
        let accounts = if target == Target::Anthropic {
            Vec::new()
        } else {
            target.bind(user_dir)?.accounts()?
        };
        if accounts.is_empty() {
            let identity = row
                .identity
                .as_deref()
                .map_or("signed in".to_owned(), clean);
            rows.push([
                row.provider.to_string(),
                identity,
                "active".into(),
                "-".into(),
            ]);
        }
        for account in &accounts {
            let state = match (account.active, account.cooling) {
                (true, true) => "active, cooling down",
                (true, false) => "active",
                (false, true) => "cooling down",
                (false, false) => "",
            };
            rows.push([
                row.provider.to_string(),
                clean(&account.label),
                state.to_owned(),
                clean(&account.key),
            ]);
        }
        listed.push(serde_json::json!({
            "provider": row.provider, "identity": row.identity, "accounts": accounts,
        }));
    }
    if json {
        return out::json(&serde_json::json!({ "providers": listed }));
    }
    if rows.is_empty() {
        out::hint("Not signed in anywhere. `dial login` lists the providers you can sign in to.");
        return Ok(());
    }
    const COLUMNS: [Column; 4] = [
        Column::new("PROVIDER").role(Role::Accent),
        Column::new("ACCOUNT").fit(Fit::Middle(16)),
        Column::new("STATE"),
        Column::new("KEY")
            .role(Role::Muted)
            .fit(Fit::Middle(12))
            .drop_at(1),
    ];
    print!("{}", out::table(&Style::stdout(), &COLUMNS, &rows));
    out::hint("\nAdd: `dial login <provider>` · switch: `dial auth accounts <provider> choose`");
    Ok(())
}

fn accounts(user_dir: &Path, provider: &str, action: Option<&AccountCommand>) -> Result<()> {
    let target = resolve_target(provider)?;
    if target == Target::Anthropic {
        bail!(
            "Claude has no multi-account picker; use `dial login anthropic` or `dial auth logout anthropic`"
        );
    }
    let store = target.bind(user_dir)?;
    match action {
        None | Some(AccountCommand::List { .. }) => {
            let accounts = store.accounts()?;
            print_list(
                target.id(),
                &accounts,
                matches!(action, Some(AccountCommand::List { json: true })),
            )
        }
        Some(AccountCommand::Select { key }) => change(&store, key, AccountMode::Select),
        Some(AccountCommand::Remove { key }) => change(&store, key, AccountMode::Remove),
        Some(AccountCommand::Choose { .. } | AccountCommand::Reauthenticate) => {
            require_interactive()?;
            let mode = match action {
                Some(AccountCommand::Choose { remove: true }) => AccountMode::Remove,
                Some(AccountCommand::Reauthenticate) => {
                    ensure!(
                        target == Target::OpenAi,
                        "exact-account sign-in is available only for ChatGPT"
                    );
                    AccountMode::Reauthenticate
                }
                _ => AccountMode::Select,
            };
            let accounts = store.accounts()?;
            println!("Store: {}", clean(&store.directory().display().to_string()));
            let account = review_account(
                &accounts,
                mode,
                &mut io::stdin().lock(),
                &mut io::stdout().lock(),
            )?;
            if let Some(account) = account {
                change(&store, &account.key, mode)
            } else {
                println!("No account changed.");
                Ok(())
            }
        }
    }
}

#[derive(Clone, Copy)]
enum AccountMode {
    Select,
    Remove,
    Reauthenticate,
}

fn change(store: &Provider, key: &str, mode: AccountMode) -> Result<()> {
    let message = match mode {
        AccountMode::Select => store.select(key)?,
        AccountMode::Remove => store.logout(Logout::Account(key))?,
        AccountMode::Reauthenticate => login::sign_in(store, Some(key))?,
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
    Ok(out::confirm_on(&prompt, input, output)?.then_some(account))
}

fn print_list(provider: &str, accounts: &[AccountSummary], json: bool) -> Result<()> {
    if json {
        out::json(&json_view(provider, accounts))?;
    } else {
        print!("{}", render(provider, accounts));
    }
    Ok(())
}

fn json_view(provider: &str, accounts: &[AccountSummary]) -> serde_json::Value {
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
