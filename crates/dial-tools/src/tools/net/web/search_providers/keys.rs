//! API keys for search services that Dial can store: the inventory every settings surface lists, and
//! the lookup `web_search` uses. An environment variable always wins over a saved key.

use super::{Env, Provider, chain, configured, grounded, json_apis, perplexity, tinyfish};
use crate::llm::catalog::{self, KeyEndpoint};
use std::path::Path;

/// A search service whose key can be saved. The key is stored under the exact URL it is sent to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SearchKey {
    provider: Provider,
    pub label: &'static str,
    /// Where the service issues keys.
    pub key_url: &'static str,
    url: &'static str,
}

const fn key(
    provider: Provider,
    label: &'static str,
    key_url: &'static str,
    url: &'static str,
) -> SearchKey {
    SearchKey {
        provider,
        label,
        key_url,
        url,
    }
}

/// Dedicated search services, in the order `auto` tries them. Model providers that can also search
/// are left out: a key saved for chat must not start paying for searches.
pub const SEARCH_KEYS: [SearchKey; 10] = [
    key(
        Provider::Exa,
        "Exa",
        "https://dashboard.exa.ai/api-keys",
        json_apis::EXA_URL,
    ),
    key(
        Provider::Brave,
        "Brave Search",
        "https://api-dashboard.search.brave.com/app/keys",
        json_apis::BRAVE_URL,
    ),
    key(
        Provider::Tavily,
        "Tavily",
        "https://app.tavily.com/home",
        json_apis::TAVILY_URL,
    ),
    key(
        Provider::Perplexity,
        "Perplexity",
        "https://console.perplexity.ai",
        perplexity::PERPLEXITY_URL,
    ),
    key(
        Provider::Kagi,
        "Kagi",
        "https://kagi.com/api/keys",
        json_apis::KAGI_URL,
    ),
    key(
        Provider::Jina,
        "Jina",
        "https://jina.ai/api-dashboard/",
        json_apis::JINA_URL,
    ),
    key(
        Provider::Serper,
        "Serper",
        "https://serper.dev/api-keys",
        json_apis::SERPER_URL,
    ),
    key(
        Provider::Firecrawl,
        "Firecrawl",
        "https://www.firecrawl.dev/app/api-keys",
        json_apis::FIRECRAWL_URL,
    ),
    key(
        Provider::Parallel,
        "Parallel",
        "https://platform.parallel.ai",
        json_apis::PARALLEL_URL,
    ),
    key(
        Provider::Tinyfish,
        "TinyFish",
        "https://agent.tinyfish.ai/api-keys",
        tinyfish::TINYFISH_URL,
    ),
];

impl SearchKey {
    /// The name `web.search_provider` accepts.
    pub fn name(&self) -> &'static str {
        self.provider.name()
    }

    /// The environment variable that overrides a saved key.
    pub fn variable(&self) -> &'static str {
        self.provider.required_env()[0]
    }

    /// The credential destination. The `search:` prefix keeps it apart from model providers.
    pub fn endpoint(&self) -> KeyEndpoint {
        KeyEndpoint {
            id: format!("search:{}", self.name()),
            label: format!("{} web search", self.label),
            base_url: self.url.into(),
        }
    }

    pub fn in_environment(&self) -> bool {
        configured(&environment, self.variable())
    }
}

fn environment(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

/// Whether Dial can store the key this variable would supply.
pub(super) fn savable(variable: &str) -> bool {
    SEARCH_KEYS.iter().any(|key| key.variable() == variable)
}

/// A provider variable's value: `env` when it is not blank, else the key saved in Dial. A credential
/// store that cannot be read gives `None`, so the provider reports its key as missing.
pub(super) fn lookup(user_dir: &Path, env: Env, variable: &str) -> Option<String> {
    if let Some(value) = env(variable).filter(|value| !value.trim().is_empty()) {
        return Some(value);
    }
    match SEARCH_KEYS.iter().find(|key| key.variable() == variable) {
        Some(_) if user_dir.as_os_str().is_empty() => None,
        Some(key) => catalog::credential_token(user_dir, key.url).ok().flatten(),
        None => grounded::saved_key(user_dir, variable),
    }
}

/// [`lookup`] over the process environment.
pub fn credential(user_dir: &Path, variable: &str) -> Option<String> {
    lookup(user_dir, &environment, variable)
}

// Trial state stays independent. Only a launcher opting in to the protected shared
// subscription directory may also use its Exa endpoint, never its other keys.
fn search_lookup(
    user_dir: &Path,
    env: Env,
    variable: &str,
    enabled: bool,
    shared: impl FnOnce() -> Option<std::path::PathBuf>,
) -> Option<String> {
    lookup(user_dir, env, variable).or_else(|| {
        if enabled && variable == "EXA_API_KEY" {
            catalog::credential_token(&shared()?, json_apis::EXA_URL)
                .ok()
                .flatten()
        } else {
            None
        }
    })
}

pub fn search_credential(user_dir: &Path, variable: &str) -> Option<String> {
    let enabled = std::env::var("DIAL_BENCH_SHARED_EXA").as_deref() == Ok("1");
    search_lookup(user_dir, &environment, variable, enabled, || {
        crate::config::paths::subscription_auth_dir(user_dir).ok()
    })
}

/// The provider names `auto` would try now, in order.
pub fn auto_order(user_dir: &Path) -> Vec<&'static str> {
    chain("auto", &|name| credential(user_dir, name))
        .unwrap_or_default()
        .into_iter()
        .map(Provider::name)
        .collect()
}

#[cfg(test)]
mod tests;
