//! Opt-in private search reuse. Cache only the primary provider's parsed results, never
//! transport data, failures, or a fallback that might mask the primary's recovery.

use super::search::SearchResult;
use super::search_providers::{self, Env, Found, Provider, Query};
use super::{Client, Config, Value, join_notes};
use crate::platform::atomic;
use std::cell::RefCell;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

// Direct mapping bounds disk use even with concurrent writers; collisions only evict.
const SLOTS: u8 = 64;
const MAX_BYTES: usize = 128 * 1024;

#[derive(serde::Serialize, serde::Deserialize)]
struct Entry {
    key: String,
    saved: u64,
    ttl: u64,
    results: Vec<SearchResult>,
    answer: Option<String>,
    note: Option<String>,
}

struct Slot {
    key: String,
    path: PathBuf,
    provider: Provider,
    secrets: Vec<String>,
    ttl: u64,
}

impl Slot {
    fn new(
        config: &Config,
        args: &Value,
        provider: Provider,
        query: &Query,
        env: Env,
    ) -> Option<Self> {
        if !args.get("cache")?.as_bool()?
            || !config.state_dir.is_absolute()
            || !config.user_dir.is_absolute()
            || !config.state_dir.starts_with(&config.user_dir)
            || !config.project_root.is_absolute()
            || config.state_dir.starts_with(&config.project_root)
        {
            return None;
        }
        // Hash the actual exchange (including credentials and endpoint) and the local
        // filters. Providers without a single HTTP exchange are deliberately ineligible.
        let secrets = RefCell::new(Vec::new());
        let request = search_providers::build(provider, query, &|name| {
            let value = env(name)?;
            if !value.trim().is_empty() {
                secrets.borrow_mut().push(value.trim().to_owned());
            }
            Some(value)
        })
        .ok()?;
        let identity = serde_json::to_vec(&(
            "search-v1",
            config.project_root.as_os_str().as_encoded_bytes(),
            provider.name(),
            args,
            query.text,
            query.limit,
            query.today,
            request.url,
            request.headers,
            request.body,
        ))
        .ok()?;
        let key = dial_core::sha256_hex(&identity);
        let slot = u8::from_str_radix(&key[..2], 16).ok()? % SLOTS;
        let path = config
            .state_dir
            .join("web-search")
            .join(format!("{slot}.json"));
        Some(Self {
            key,
            path,
            provider,
            secrets: secrets.into_inner(),
            ttl: if query.recency.is_some() { 60 } else { 120 },
        })
    }

    fn read(&self, now: u64, query: &Query) -> Option<Found> {
        let bytes = atomic::read_private(&self.path).ok()??;
        if bytes.len() > MAX_BYTES {
            return None;
        }
        let entry: Entry = serde_json::from_slice(&bytes).ok()?;
        let age = now.checked_sub(entry.saved)?;
        if entry.key != self.key
            || age >= self.ttl.min(entry.ttl)
            || entry.results.is_empty()
            || entry.results.len() > query.limit
        {
            return None;
        }
        let count = entry.results.len();
        let (results, _) = query.filter.apply(entry.results);
        if results.len() != count {
            return None;
        }
        Some(Found {
            provider: self.provider,
            results,
            answer: entry.answer,
            domain_note: join_notes([entry.note, Some(format!("cached search, {age}s old"))]),
        })
    }

    fn store(self, found: &Found, saved: u64, ttl: u64) {
        if ttl == 0 || found.provider != self.provider || found.results.is_empty() {
            return;
        }
        let entry = Entry {
            key: self.key,
            saved,
            ttl: ttl.min(self.ttl),
            results: found.results.clone(),
            answer: found.answer.clone(),
            note: found.domain_note.clone(),
        };
        if let Ok(data) = serde_json::to_string(&entry)
            && data.len() <= MAX_BYTES
            && !self.secrets.iter().any(|value| data.contains(value))
            && let Some(parent) = self.path.parent()
            && atomic::private_dir(parent).is_ok()
        {
            let _ = atomic::write_private_volatile(&self.path, data.as_bytes());
        }
    }
}

pub(super) fn search(
    config: &Config,
    args: &Value,
    providers: &[Provider],
    query: &Query,
    env: Env,
    client: &Client,
    fetch: impl FnOnce(&Client) -> Result<Found, String>,
) -> Result<(Found, bool), String> {
    if client.is_interrupted() {
        return Err("web request cancelled".into());
    }
    let Some(slot) = providers
        .first()
        .and_then(|p| Slot::new(config, args, *p, query, env))
    else {
        return fetch(client).map(|found| (found, false));
    };
    let Ok(now) = SystemTime::now().duration_since(UNIX_EPOCH) else {
        return fetch(client).map(|found| (found, false));
    };
    if let Some(found) = slot.read(now.as_secs(), query) {
        return Ok((found, true));
    }
    let scoped = client.for_search();
    let found = fetch(&scoped)?;
    // A credential may have changed while the provider chain was running.
    if Slot::new(config, args, slot.provider, query, env).is_some_and(|after| after.key == slot.key)
    {
        slot.store(&found, now.as_secs(), scoped.reuse_for().as_secs());
    }
    Ok((found, false))
}

#[cfg(test)]
mod tests;
