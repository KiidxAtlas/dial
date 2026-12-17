//! Short-lived search failures belong to a tool instance, not a global blacklist.
use super::fetch::Response;
use super::search;
use super::search_providers::{ALL, Provider, is_scraper, scraper_wall};
use std::hash::{BuildHasher, Hash, RandomState};
use std::sync::Mutex;
use std::time::{Duration, Instant};
/// The guarded client checks cancellation again before sending. Never replay
/// a POST, a transport error with unknown status, or a server-directed delay.
pub(in crate::tools::net::web) fn send_search(
    get: bool,
    mut send: impl FnMut() -> Result<Response, String>,
) -> Result<Response, String> {
    let response = send()?;
    if get && matches!(response.status, 502..=504) && response.retry_after.is_none() {
        drop(response);
        return send();
    }
    Ok(response)
}

#[derive(Default)]
pub(in crate::tools::net::web) struct Readiness {
    hashes: RandomState,
    blocks: Mutex<Vec<Block>>,
}

struct Block {
    provider: Option<Provider>, // None is the custom endpoint
    config: u64,
    request: Option<u64>,
    until: Option<Instant>,
    reason: String,
}

impl Readiness {
    /// Keep only keyed fingerprints, never URLs, credentials, queries or response bodies.
    /// Do not hold the lock during I/O. Already-running calls may complete independently.
    pub(in crate::tools::net::web) fn exchange(
        &self,
        provider: Option<Provider>,
        config: impl Hash,
        request: impl Hash,
        send: impl FnOnce() -> Result<Response, String>,
    ) -> Result<Response, String> {
        let config = self.hashes.hash_one(config);
        let request = self.hashes.hash_one(request);
        if let Some(reason) = self.blocked(provider, config, request, Instant::now()) {
            return Err(format!("skipped: {reason}"));
        }
        let response = send()?;
        let status = response.status;
        let scraper = provider.is_some_and(is_scraper);
        let (reason, seconds, same_request) = match status {
            429 => (
                "HTTP 429 rate limit; wait before retrying".into(),
                Some(response.retry_after.map_or(60, |d| d.as_secs().clamp(60, 86400))),
                false,
            ),
            401 | 403 if scraper => (
                format!("HTTP {status} scraper blocked; try another provider"),
                Some(300),
                false,
            ),
            401 | 403 => (
                format!("HTTP {status} access denied; check provider credentials and permissions"),
                None,
                false,
            ),
            422 if provider == Some(Provider::Brave) && invalid_brave_key(&response.body) => (
                "HTTP 422 invalid subscription token; update BRAVE_API_KEY before retrying".into(),
                None,
                false,
            ),
            422 => (
                "HTTP 422 request rejected; shorten query, adjust filters or check provider configuration; do not repeat unchanged".into(),
                Some(300),
                true,
            ),
            200..=299 if challenged(provider, &response.body) => (
                format!("HTTP {status} bot check (captcha or challenge); wait or use another provider"),
                Some(300),
                false,
            ),
            200..=299 => return Ok(response),
            _ => return Err(format!("HTTP {status}")),
        };
        let mut blocks = self
            .blocks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // Bound rejected request history, without evicting account-level refusals.
        if blocks.len() >= ALL.len() + 32
            && let Some(index) = blocks.iter().position(|block| block.request.is_some())
        {
            blocks.remove(index);
        }
        if !same_request {
            blocks.retain(|block| block.provider != provider || block.request.is_some());
        }
        blocks.push(Block {
            provider,
            config,
            request: same_request.then_some(request),
            until: seconds.map(|s| Instant::now() + Duration::from_secs(s)),
            reason: reason.clone(),
        });
        Err(reason)
    }

    fn blocked(
        &self,
        provider: Option<Provider>,
        config: u64,
        request: u64,
        now: Instant,
    ) -> Option<String> {
        let mut blocks = self
            .blocks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        blocks.retain(|block| {
            block.until.is_none_or(|until| until > now)
                && (block.provider != provider || block.config == config)
        });
        let block = blocks.iter().find(|block| {
            block.provider == provider && block.request.is_none_or(|id| id == request)
        })?;
        Some(match block.until {
            Some(until) => format!(
                "{} ({}s cooldown remaining)",
                block.reason,
                (until - now).as_secs() + 1
            ),
            None => format!("{} (until configuration changes)", block.reason),
        })
    }
}

fn invalid_brave_key(body: &[u8]) -> bool {
    serde_json::from_slice::<serde_json::Value>(body)
        .is_ok_and(|value| value["error"]["code"] == "SUBSCRIPTION_TOKEN_INVALID")
}

fn challenged(provider: Option<Provider>, body: &[u8]) -> bool {
    if provider.is_some_and(|provider| !is_scraper(provider)) {
        return false;
    }
    let page = String::from_utf8_lossy(body);
    match provider {
        Some(Provider::DuckDuckGo) | None => search::bot_check(&page),
        Some(provider) => scraper_wall(provider, &page),
    }
}

#[cfg(test)]
mod tests;
