//! Optional process-start snapshot. The operator pins a dedicated public key separately
//! from the distributable file. Do not read either setting from a project configuration.
use super::{ModelFact, ModelFile, Row, list_price, validate_effort_wire};
use base64::{Engine, engine::general_purpose::STANDARD};
use ring::signature::{ED25519, UnparsedPublicKey};
use serde::Deserialize;
use std::{
    collections::{HashMap, HashSet},
    io::Read,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

const MAX_BYTES: u64 = 4 * 1024 * 1024;
const INVALID: &str = "Invalid model metadata update";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Update {
    schema: String,
    expires: u64,
    models: HashMap<String, Vec<Row>>,
}

pub(super) fn load(file: &mut ModelFile) -> Result<Option<usize>, &'static str> {
    let Some(path) = std::env::var_os("DIAL_MODEL_CARDS") else {
        return Ok(None);
    };
    let path = Path::new(&path);
    if !path.is_absolute() {
        return Err("DIAL_MODEL_CARDS must be an absolute path");
    }
    let key = std::env::var("DIAL_MODEL_CARDS_PUBLIC_KEY")
        .ok()
        .and_then(|value| STANDARD.decode(value).ok())
        .filter(|key| key.len() == 32)
        .ok_or("Missing or invalid model metadata public key")?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| INVALID)?;
    let input = crate::platform::fs::open_nofollow_nonblocking(
        std::fs::OpenOptions::new().read(true),
        path,
    )
    .map_err(|_| "Cannot open model metadata update")?;
    if !input
        .metadata()
        .is_ok_and(|m| m.is_file() && m.len() <= MAX_BYTES)
    {
        return Err(INVALID);
    }
    let mut data = Vec::new();
    input
        .take(MAX_BYTES + 1)
        .read_to_end(&mut data)
        .map_err(|_| INVALID)?;
    apply(file, &data, &key, now.as_secs()).map(Some)
}

fn apply(file: &mut ModelFile, bytes: &[u8], key: &[u8], now: u64) -> Result<usize, &'static str> {
    if bytes.len() as u64 > MAX_BYTES {
        return Err(INVALID);
    }
    let (signature, payload) = bytes.split_at_checked(64).ok_or(INVALID)?;
    UnparsedPublicKey::new(&ED25519, key)
        .verify(payload, signature)
        .map_err(|_| "Model metadata signature verification failed")?;
    let update: Update = serde_json::from_slice(payload).map_err(|_| INVALID)?;
    if update.schema != "dial-model-cards-v1" || update.models.is_empty() {
        return Err(INVALID);
    }
    if update.expires <= now {
        return Err("Expired model metadata update");
    }
    // Validate the entire batch before touching the fallback. Routing is always bundled.
    let mut count = 0;
    for (provider, rows) in &update.models {
        let existing = file.models.get(provider).ok_or(INVALID)?;
        if rows.is_empty() {
            return Err(INVALID);
        }
        // Introducing a case collision would change which existing route a folded ID uses.
        let exact: HashSet<_> = existing.iter().map(|row| row.id.as_str()).collect();
        let mut folded: HashSet<_> = existing
            .iter()
            .map(|row| row.id.to_ascii_lowercase())
            .collect();
        let mut ids = HashSet::new();
        for row in rows {
            if row.id.is_empty()
                || row.id.len() > 512
                || row.id.trim() != row.id
                || row.id.chars().any(char::is_control)
                || !ids.insert(&row.id)
                || (!exact.contains(row.id.as_str()) && !folded.insert(row.id.to_ascii_lowercase()))
                || row.w.is_some()
                || row.c == Some(0)
                || row.o == Some(0)
                || row.r > 1
                || row.v > 1
                || row.a > 3
                || (!row.e.is_empty() && row.t.is_none())
                || row
                    .e
                    .iter()
                    .enumerate()
                    .any(|(i, effort)| row.e[..i].contains(effort))
                || row.d.is_some_and(|default| !row.e.contains(&default))
                || (row.f.contains(&ModelFact::Sampling) && row.f.contains(&ModelFact::NoSampling))
                || validate_effort_wire(row).is_err()
                || ((row.p.is_some() || row.lc.is_some() || row.tb.is_some())
                    && list_price(row).is_none())
            {
                return Err(INVALID);
            }
            count += 1;
        }
    }
    for (provider, rows) in update.models {
        let existing = file.models.entry(provider).or_default();
        let positions: HashMap<_, _> = existing
            .iter()
            .enumerate()
            .map(|(i, row)| (row.id.clone(), i))
            .collect();
        for mut row in rows {
            if let Some(&index) = positions.get(&row.id) {
                row.w = existing[index].w;
                existing[index] = row;
            } else {
                existing.push(row);
            }
        }
    }
    Ok(count)
}

#[cfg(test)]
mod tests;
