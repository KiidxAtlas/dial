//! GitHub Copilot device sign-in. Public github.com uses the minimal-grant OpenCode OAuth app;
//! a GitHub Enterprise domain keeps the GitHub-owned Copilot CLI app, because private instances
//! run their own OAuth registry. After sign-in the plan-specific API endpoint GitHub advertises
//! (`endpoints.api`) is stored and becomes the request base URL.
use super::super::model_config::ApiProtocol;
use super::{Access, Credentials, Flow, Login, util};
use anyhow::{Context, Result, ensure};
use serde_json::Value;

pub const FLOW: Flow = Flow {
    id: "copilot",
    name: "GitHub Copilot",
    base_url: PUBLIC_API_BASE,
    protocol: ApiProtocol::Copilot,
    needs_terminal: false,
    subscription: true,
    login,
    refresh: None,
    access,
};

const PUBLIC_API_BASE: &str = "https://api.githubcopilot.com";
const OPENCODE_CLIENT_ID: &str = "Ov23li8tweQw6odWQebz";
const COPILOT_CLI_CLIENT_ID: &str = "Ov23ctDVkRmgkPke0Mmm";
const GITHUB_USER_AGENT: &str = "copilot/1.0.82";
const PUBLIC_GITHUB_HOSTS: [&str; 3] = ["github.com", "api.github.com", "www.github.com"];

fn login(login: &Login<'_>) -> Result<Credentials> {
    let input = login.ui.prompt(
        "GitHub Enterprise URL/domain (blank for github.com)",
        Some("company.ghe.com"),
        true,
    )?;
    let enterprise = enterprise_domain(&input)?;
    let domain = enterprise.as_deref().unwrap_or("github.com");
    let client_id = if enterprise.is_some() {
        COPILOT_CLI_CLIENT_ID
    } else {
        OPENCODE_CLIENT_ID
    };
    let response = util::request(
        "POST",
        &format!("https://{domain}/login/device/code"),
        &[
            ("accept", "application/json"),
            ("content-type", "application/x-www-form-urlencoded"),
        ],
        util::Body::Form(&[("client_id", client_id), ("scope", "read:user")]),
        &login.cancel,
    )?;
    ensure!(
        response.ok(),
        "GitHub device authorization failed (HTTP {})",
        response.status
    );
    let v = response.json()?;
    let device = v["device_code"]
        .as_str()
        .context("GitHub response omitted device_code")?;
    let user = v["user_code"]
        .as_str()
        .context("GitHub response omitted user_code")?;
    let default_url = format!("https://{domain}/login/device");
    let url = v["verification_uri"].as_str().unwrap_or(&default_url);
    login.open(url, Some(&format!("Enter code {user}")));
    let d = device.to_owned();
    let token: Value = util::poll_device(
        v["interval"].as_u64(),
        v["expires_in"].as_u64(),
        &login.cancel,
        || {
            let r = util::request(
                "POST",
                &format!("https://{domain}/login/oauth/access_token"),
                &[
                    ("accept", "application/json"),
                    ("content-type", "application/x-www-form-urlencoded"),
                ],
                util::Body::Form(&[
                    ("client_id", client_id),
                    ("device_code", &d),
                    ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
                ]),
                &login.cancel,
            )?;
            Ok(util::classify_device_response(&r))
        },
    )?;
    let access = util::token_field(&token, "/access_token", "GitHub")?;
    // Best effort: without it the enterprise or public default endpoint still serves requests.
    let api_endpoint = util::request(
        "GET",
        &format!(
            "{}/copilot_internal/user",
            github_api_base(enterprise.as_deref())
        ),
        &[
            ("accept", "application/json"),
            ("authorization", &format!("token {access}")),
            ("user-agent", GITHUB_USER_AGENT),
        ],
        util::Body::Empty,
        &login.cancel,
    )
    .ok()
    .filter(util::Response::ok)
    .and_then(|r| r.json().ok())
    .and_then(|user| advertised_api_endpoint(&user));
    Ok(Credentials {
        access,
        expires_at_ms: util::NEVER_EXPIRES,
        enterprise_url: enterprise,
        api_endpoint,
        ..Credentials::default()
    })
}

/// Request route for a grant: the advertised plan endpoint, else the enterprise Copilot API host,
/// else the public default. Enterprise grants identify as the Copilot CLI, the identity their
/// private endpoint accepts.
fn access(credentials: &Credentials) -> Result<Access> {
    let mut access = super::bearer(credentials)?;
    let enterprise = credentials
        .enterprise_url
        .as_deref()
        .and_then(|value| enterprise_domain(value).ok().flatten());
    access.base_url = credentials
        .api_endpoint
        .as_deref()
        .and_then(normalize_api_endpoint)
        .or_else(|| enterprise.as_deref().map(enterprise_api_base));
    if enterprise.is_some() {
        access.headers.push((
            "Copilot-Integration-Id".into(),
            super::super::copilot::CLI_INTEGRATION_ID.into(),
        ));
    }
    Ok(access)
}

/// `None` for blank input or a public GitHub host; the bare lowercase host otherwise.
fn enterprise_domain(input: &str) -> Result<Option<String>> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let without_scheme = trimmed.split_once("://").map_or(trimmed, |(_, rest)| rest);
    let host = without_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default()
        .rsplit('@')
        .next()
        .unwrap_or_default();
    let host = host
        .split(':')
        .next()
        .unwrap_or_default()
        .trim_end_matches('.')
        .to_ascii_lowercase();
    ensure!(
        !host.is_empty()
            && host.contains('.')
            && host
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.'),
        "invalid GitHub Enterprise URL or domain"
    );
    Ok((!PUBLIC_GITHUB_HOSTS.contains(&host.as_str())).then_some(host))
}

fn enterprise_api_base(domain: &str) -> String {
    if domain.starts_with("copilot-api.") {
        format!("https://{domain}")
    } else {
        format!("https://copilot-api.{domain}")
    }
}

fn github_api_base(enterprise: Option<&str>) -> String {
    match enterprise {
        Some(domain) if domain.starts_with("api.") => format!("https://{domain}"),
        Some(domain) => format!("https://api.{domain}"),
        None => "https://api.github.com".into(),
    }
}

fn advertised_api_endpoint(user: &Value) -> Option<String> {
    normalize_api_endpoint(user.pointer("/endpoints/api")?.as_str()?)
}

/// Only an HTTPS URL without credentials, query or fragment may carry the bearer.
fn normalize_api_endpoint(value: &str) -> Option<String> {
    let trimmed = value.trim().trim_end_matches('/');
    let rest = trimmed.strip_prefix("https://")?;
    let host = rest.split('/').next()?;
    (!host.is_empty() && !trimmed.contains(['@', '?', '#', ' '])).then(|| trimmed.to_owned())
}

#[cfg(test)]
mod tests;
