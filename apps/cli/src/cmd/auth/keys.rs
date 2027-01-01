//! URL-scoped key edits through the saved credential owner. Saving never contacts a provider
//! unless the user separately opts in to verifying a key for a provider Dial can check.

use super::{choose_index, clean, login, require_interactive};
use crate::args::KeyCommand;
use anyhow::{Result, ensure};
use dial::cli::out;
use dial::config::{paths::Layout, settings_store};
use dial::llm::{
    auth::SecretToken,
    catalog::{self, KeyEndpoint},
    provider,
};
use dial::tools::net::web;
use std::{
    io::{self, Write as _},
    sync::atomic::AtomicBool,
};

fn endpoints(layout: &Layout) -> Result<Vec<KeyEndpoint>> {
    let config = settings_store::load_config(layout, &toml::Table::new())?;
    let mut rows: Vec<_> = catalog::key_providers()
        .map(|row| KeyEndpoint {
            id: row.id.clone(),
            label: row.label.clone(),
            base_url: row.base_url.clone(),
        })
        .chain(web::SEARCH_KEYS.iter().map(web::SearchKey::endpoint))
        .chain(catalog::configured_key_endpoints(&config))
        .filter(|row| {
            !row.base_url.contains('#') && provider::endpoint_url(&row.base_url, true).is_ok()
        })
        .collect();
    rows.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(rows)
}

/// `endpoint` narrows the list to one URL. It comes from Dial's own errors, never from an argument:
/// a key pasted there would reach the shell history.
pub(super) fn run(layout: &Layout, action: &KeyCommand, endpoint: Option<&str>) -> Result<()> {
    require_interactive()?;
    let saved = catalog::stored_credential_urls(&layout.user_dir);
    let mut endpoints = endpoints(layout)?;
    let remove = matches!(action, KeyCommand::Remove);
    if remove {
        endpoints.retain(|row| saved.contains(&row.base_url));
    }
    if let Some(wanted) = endpoint
        && endpoints.iter().any(|row| same_url(&row.base_url, wanted))
    {
        endpoints.retain(|row| same_url(&row.base_url, wanted));
    }
    if endpoints.is_empty() {
        println!("No matching API-key endpoints.");
        return Ok(());
    }
    let verb = if remove { "Remove" } else { "Set" };
    let target = {
        let mut input = io::stdin().lock();
        let mut output = io::stdout().lock();
        let only = endpoints.len() == 1 && !remove;
        for (i, row) in endpoints.iter().enumerate().filter(|_| !only) {
            let status = if saved.contains(&row.base_url) {
                "saved"
            } else {
                "not saved"
            };
            writeln!(
                output,
                "{}. {} [{}] · {status}",
                i + 1,
                clean(&row.label),
                clean(&row.id)
            )?;
        }
        let choice = if only {
            Some(0)
        } else {
            choose_index(
                "API-key endpoint number",
                endpoints.len(),
                &mut input,
                &mut output,
            )?
        };
        let Some(index) = choice else {
            writeln!(output, "No API key changed.")?;
            return Ok(());
        };
        let target = &endpoints[index];
        let prompt = format!(
            "{verb} the key for {} [{}] at {}?\nStore: {}. Other projects using this exact URL share the key. No reload will run, and no network request runs unless you separately choose verification.",
            clean(&target.label),
            clean(&target.id),
            clean(&target.base_url),
            clean(&layout.user_dir.display().to_string())
        );
        if !out::confirm_on(&prompt, &mut input, &mut output)? {
            writeln!(output, "No API key changed.")?;
            return Ok(());
        }
        target
    };
    let mut token = if remove {
        None
    } else {
        Some(SecretToken::new(login::read_secret_tty(
            "New API key (hidden; Enter cancels)",
            None,
            true,
            &AtomicBool::new(false),
        )?))
    };
    if token
        .as_ref()
        .is_some_and(|token| token.as_str().is_empty())
    {
        println!("No API key changed.");
        return Ok(());
    }
    let verify = match token.as_mut() {
        Some(_) if verifiable(target) => {
            let prompt = format!(
                "Verify this key with {} at {} before saving? One authenticated request is sent; if it fails, nothing is saved. Answering no saves it without verification.",
                clean(&target.id),
                clean(&target.base_url)
            );
            out::confirm_on(&prompt, &mut io::stdin().lock(), &mut io::stdout().lock())?
        }
        _ => false,
    };
    if verify && let Some(token) = token.as_mut() {
        apply_verified(layout, target, token)?;
        println!(
            "{} API key verified and saved; sign-ins and running service settings were not changed.",
            clean(&target.id)
        );
        return Ok(());
    }
    apply(layout, target, token.as_ref())?;
    println!(
        "{}; sign-ins and running service settings were not changed.",
        if remove {
            "API key removed"
        } else {
            "API key saved (not verified)"
        }
    );
    Ok(())
}

fn same_url(a: &str, b: &str) -> bool {
    a.trim_end_matches('/') == b.trim_end_matches('/')
}

/// Providers whose key the saved-credential owner can check with one authenticated request.
fn verifiable(target: &KeyEndpoint) -> bool {
    matches!(target.id.as_str(), "openai" | "anthropic" | "gemini")
        || target.id == "openrouter" && target.base_url == catalog::OPENROUTER_BASE_URL
}

/// Verify with the provider, then save through the same owner; a refusal saves nothing.
fn apply_verified(layout: &Layout, target: &KeyEndpoint, token: &mut SecretToken) -> Result<()> {
    ensure!(
        endpoints(layout)?.contains(target),
        "Saved endpoint changed; review it again"
    );
    ensure!(
        verifiable(target),
        "This endpoint cannot be verified; nothing was saved"
    );
    catalog::verify_and_save_credential(
        &layout.user_dir,
        &target.id,
        &target.base_url,
        token.as_mut_string(),
    )
}

fn apply(layout: &Layout, target: &KeyEndpoint, token: Option<&SecretToken>) -> Result<()> {
    // Re-resolve from disk after terminal input; never retarget to a different endpoint.
    ensure!(
        endpoints(layout)?.contains(target),
        "Saved endpoint changed; review it again"
    );
    if let Some(token) = token {
        catalog::save_credential(&layout.user_dir, &target.base_url, token.as_str())
    } else {
        catalog::remove_credential(&layout.user_dir, &target.base_url)
    }
}

#[cfg(test)]
mod tests;
