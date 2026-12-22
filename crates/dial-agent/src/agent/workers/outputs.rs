//! Session-local output revisions and explicit dependency pins for live workers.
//!
//! Outputs are readable before their producer settles. A pin authorizes use only while its exact
//! revision and all of that revision's own inputs remain current. A retained historical revision
//! is inspectable, but inspecting it never changes a pin.

use super::mailbox::PARENT;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    fmt,
    sync::{Arc, Mutex, MutexGuard},
};

pub(super) const MAX_JOBS: usize = 256;
const MAX_INPUTS: usize = 8;
const MAX_NAMES: usize = 8;
const MAX_NAME_BYTES: usize = 32;
const MAX_DATA_BYTES: usize = 8 * 1024;
const KEEP_REVISIONS: usize = 4;

#[derive(Clone, Default)]
pub(in crate::agent) struct Outputs(Arc<Mutex<State>>);

#[derive(Debug, PartialEq, Eq)]
pub(in crate::agent) enum Readiness {
    Waiting(Vec<String>),
    Ready,
    Blocked(String),
}

/// Keep this alive through promotion so a concurrent revision or failure cannot revoke the
/// validated pins between the check and the commit.
pub(in crate::agent) struct Current<'a> {
    _guard: MutexGuard<'a, State>,
}

#[derive(Default)]
struct State {
    jobs: BTreeMap<u64, Job>,
    revoked: bool,
    // Runtime live-job IDs are monotonic. Even after eviction an old ID cannot reuse its refs.
    high_water: u64,
}

#[derive(Default)]
struct Job {
    phase: Phase,
    pipeline: bool,
    inputs: BTreeMap<Key, Input>,
    outputs: BTreeMap<String, VecDeque<Revision>>,
}

#[derive(Default, PartialEq, Eq)]
enum Phase {
    #[default]
    Open,
    Successful,
    Failed,
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Key {
    producer: u64,
    name: String,
}

#[derive(Default)]
struct Input {
    pin: Option<u64>,
    notified: Option<Availability>,
}

type Pins = BTreeMap<Key, u64>;

struct Revision {
    number: u64,
    // Store encoded JSON to keep retained bytes bounded independent of the shape of the data.
    data: Vec<u8>,
    inputs: Pins,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Availability {
    Current(u64),
    Waiting,
    Blocked,
}

fn positive_integer(text: &str) -> Option<u64> {
    if text.starts_with('0') || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

fn task_number(id: &str) -> Option<u64> {
    positive_integer(id.strip_prefix("task-")?)
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_NAME_BYTES
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

impl Key {
    fn parse(text: &str) -> Result<Self, String> {
        if let Some((id, name)) = text.split_once('/')
            && let Some(producer) = task_number(id)
            && valid_name(name)
        {
            return Ok(Self {
                producer,
                name: name.into(),
            });
        }
        Err(format!(
            "invalid collaboration key {text:?}; expected task-N/name (1-{MAX_NAME_BYTES} ASCII letters, digits, underscores or hyphens in name)"
        ))
    }

    fn reference(&self, number: u64) -> String {
        format!("{self}@{number}")
    }
}

impl fmt::Display for Key {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(out, "task-{}/{}", self.producer, self.name)
    }
}

fn input_keys(
    values: impl IntoIterator<Item = Result<Key, String>>,
) -> Result<BTreeSet<Key>, String> {
    let mut keys = BTreeSet::new();
    for key in values {
        let key = key?;
        if keys.contains(&key) {
            return Err(format!("duplicate collaboration input {key}"));
        }
        if keys.len() == MAX_INPUTS {
            return Err(format!(
                "at most {MAX_INPUTS} collaboration inputs are allowed"
            ));
        }
        keys.insert(key);
    }
    Ok(keys)
}

pub(in crate::agent) fn validate_inputs(args: &Value) -> Result<Vec<String>, String> {
    let Some(inputs) = args.get("inputs") else {
        return Ok(Vec::new());
    };
    let inputs = inputs
        .as_array()
        .ok_or("inputs must be an array of task-N/name keys")?;
    input_keys(inputs.iter().map(|value| {
        Key::parse(
            value
                .as_str()
                .ok_or("each input must be a task-N/name string")?,
        )
    }))?;
    Ok(inputs
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect())
}

impl Outputs {
    fn lock(&self) -> Result<MutexGuard<'_, State>, String> {
        let state = self
            .0
            .lock()
            .map_err(|_| "collaboration ledger was interrupted")?;
        if state.revoked {
            return Err("collaboration session has closed".into());
        }
        Ok(state)
    }

    /// Close a replaced session even when detached workers still hold clones of this ledger.
    pub(in crate::agent) fn revoke(&self) {
        if let Ok(mut state) = self.lock() {
            state.revoked = true;
            state.jobs.clear();
        }
    }

    /// Register before retiring any live history. If that history needs a vacancy, choose from
    /// settled jobs in oldest-first order, without breaking any of the new job's inputs.
    pub(super) fn register(
        &self,
        id: &str,
        inputs: &[String],
        eviction_candidates: Option<&[String]>,
    ) -> Result<Option<String>, String> {
        self.register_job(id, inputs, eviction_candidates, false)
    }

    pub(super) fn register_step(&self, id: &str, inputs: &[String]) -> Result<(), String> {
        self.register_job(id, inputs, None, true).map(|_| ())
    }

    fn register_job(
        &self,
        id: &str,
        inputs: &[String],
        eviction_candidates: Option<&[String]>,
        pipeline: bool,
    ) -> Result<Option<String>, String> {
        let number = task_number(id).ok_or("collaboration requires a live task-N identity")?;
        let keys = input_keys(inputs.iter().map(|input| Key::parse(input)))?;
        let mut state = self.lock()?;
        if number <= state.high_water {
            return Err(format!(
                "collaboration job {id} cannot reuse an earlier live task name"
            ));
        }
        for key in &keys {
            if !state.jobs.contains_key(&key.producer) {
                return Err(format!(
                    "collaboration input {key} must name an earlier tracked collaborating job"
                ));
            }
        }
        let evicted = if let Some(candidates) = eviction_candidates {
            let mut protected = BTreeSet::new();
            let mut producers: Vec<_> = keys.iter().map(|key| key.producer).collect();
            while let Some(producer) = producers.pop() {
                if protected.insert(producer)
                    && let Some(job) = state.jobs.get(&producer)
                {
                    producers.extend(job.inputs.keys().map(|key| key.producer));
                }
            }
            Some(
                candidates
                    .iter()
                    .find_map(|id| {
                        let number = task_number(id)?;
                        (!protected.contains(&number)).then_some((id, number))
                    })
                    .ok_or("live job history is full without evicting collaboration inputs")?,
            )
        } else {
            None
        };
        if state.jobs.len() == MAX_JOBS
            && evicted.is_none_or(|(_, number)| !state.jobs.contains_key(&number))
        {
            return Err("collaboration job history is full".into());
        }
        if let Some((_, number)) = evicted {
            state.jobs.remove(&number);
        }
        state.high_water = number;
        state.jobs.insert(
            number,
            Job {
                pipeline,
                inputs: keys
                    .into_iter()
                    .map(|key| (key, Input::default()))
                    .collect(),
                ..Job::default()
            },
        );
        Ok(evicted.map(|(id, _)| id.clone()))
    }

    pub(in crate::agent) fn discard(&self, id: &str) {
        if let Some(number) = task_number(id)
            && let Ok(mut state) = self.lock()
        {
            state.jobs.remove(&number);
        }
    }

    pub(in crate::agent) fn finish(&self, id: &str, successful: bool) {
        if let Some(number) = task_number(id)
            && let Ok(mut state) = self.lock()
            && let Some(job) = state.jobs.get_mut(&number)
            && job.phase == Phase::Open
        {
            job.phase = if successful {
                Phase::Successful
            } else {
                Phase::Failed
            };
        }
    }

    pub(in crate::agent) fn readiness(&self, id: &str) -> Readiness {
        let state = match self.lock() {
            Ok(state) => state,
            Err(error) => return Readiness::Blocked(error),
        };
        let Some(job) = task_number(id).and_then(|number| state.jobs.get(&number)) else {
            return Readiness::Blocked(format!("unknown collaboration job {id}"));
        };
        if job.phase == Phase::Failed {
            return Readiness::Blocked(format!("collaboration job {id} failed"));
        }
        let mut snapshot = Snapshot::new(&state);
        let mut waiting = Vec::new();
        for key in job.inputs.keys() {
            match snapshot.availability(key) {
                Availability::Current(_) => {}
                Availability::Waiting => waiting.push(key.to_string()),
                Availability::Blocked => {
                    return Readiness::Blocked(format!(
                        "collaboration input {key} has no current revision and its producer cannot publish one"
                    ));
                }
            }
        }
        if waiting.is_empty() {
            Readiness::Ready
        } else {
            Readiness::Waiting(waiting)
        }
    }

    fn encode(data: &Value) -> Result<Vec<u8>, String> {
        let data = serde_json::to_vec(data).map_err(|error| error.to_string())?;
        if data.len() > MAX_DATA_BYTES {
            return Err(format!(
                "collaboration output exceeds {MAX_DATA_BYTES} JSON bytes"
            ));
        }
        // Programmatically constructed Values may exceed the JSON decoder's nesting
        // limit. Do not offer a draft that later cannot be consumed.
        serde_json::from_slice::<Value>(&data)
            .map_err(|error| format!("invalid collaboration output: {error}"))?;
        Ok(data)
    }

    /// Only the controller can release an `after` dependency. Commit the final revision and
    /// success together so a waiting consumer never sees a speculative result.
    pub(super) fn finish_step(&self, id: &str, report: &Value) -> Result<Value, String> {
        let payload = report
            .get("data")
            .cloned()
            .unwrap_or_else(|| json!({"text": report["result"]}));
        let data = Self::encode(&payload).or_else(|_| {
            let text = report["result"].as_str().unwrap_or("");
            let preview = |limit| {
                let end = text.floor_char_boundary(limit);
                Self::encode(&json!({"text": &text[..end], "truncated": true, "artifact": report["artifact"]}))
            };
            // A control byte can expand to six JSON bytes. Keep the ordinary 6 KiB
            // preview where possible and reserve room for metadata in the fallback.
            preview(6 * 1024).or_else(|_| preview((MAX_DATA_BYTES - 512) / 6))
        })?;
        let mut state = self.lock()?;
        let number = state.open_number(id)?;
        if !state.jobs[&number].pipeline {
            return Err("not a pipeline step".into());
        }
        let receipt = state.publish(id, "result", data)?;
        state
            .jobs
            .get_mut(&number)
            .expect("job still tracked")
            .phase = Phase::Successful;
        Ok(receipt)
    }

    pub(in crate::agent) fn call(&self, id: &str, args: &Value) -> Result<Value, String> {
        let fields = args.as_object().ok_or("collaboration must be an object")?;
        match (
            fields.get("publish"),
            fields.get("consume"),
            fields.get("data"),
            fields.len(),
        ) {
            (Some(Value::String(name)), None, Some(data), 2) => {
                if id == PARENT {
                    return Err("the parent can inspect outputs but cannot publish".into());
                }
                if !valid_name(name) {
                    return Err(format!(
                        "output name must be 1-{MAX_NAME_BYTES} ASCII letters, digits, underscores or hyphens"
                    ));
                }
                let data = Self::encode(data)?;
                let mut state = self.lock()?;
                let number = state.open_number(id)?;
                let job = &state.jobs[&number];
                if job.pipeline {
                    if name == "result" {
                        return Err("result is reserved for a successful pipeline step".into());
                    }
                    if job.outputs.len() >= MAX_NAMES - 1 && !job.outputs.contains_key(name) {
                        return Err("one output slot is reserved for the pipeline result".into());
                    }
                }
                state.publish(id, name, data)
            }
            (None, Some(Value::String(reference)), None, 1) => {
                let (key, number) = if let Some((key, number)) = reference.split_once('@') {
                    (
                        Key::parse(key)?,
                        Some(
                            positive_integer(number)
                                .ok_or("expected a positive @revision number")?,
                        ),
                    )
                } else {
                    (Key::parse(reference)?, None)
                };
                self.lock()?.consume(id, &key, number)
            }
            _ => Err(
                "expected {publish: name, data: JSON} or {consume: task-N/name[@revision]}".into(),
            ),
        }
    }

    pub(in crate::agent) fn updates(&self, id: &str) -> Vec<String> {
        let Some(number) = task_number(id) else {
            return Vec::new();
        };
        let Ok(mut state) = self.lock() else {
            return Vec::new();
        };
        let Some(job) = state
            .jobs
            .get(&number)
            .filter(|job| job.phase == Phase::Open)
        else {
            return Vec::new();
        };
        let mut snapshot = Snapshot::new(&state);
        let observed: Vec<_> = job
            .inputs
            .keys()
            .map(|key| (key.clone(), snapshot.availability(key)))
            .collect();
        let mut summaries = Vec::new();
        for (key, current) in observed {
            let input = &mut state
                .jobs
                .get_mut(&number)
                .expect("job still tracked")
                .inputs;
            let previous = input
                .get_mut(&key)
                .expect("input still declared")
                .notified
                .replace(current);
            if previous == Some(current) {
                continue;
            }
            match (previous, current) {
                (Some(Availability::Current(old)), Availability::Current(new)) => summaries.push(format!(
                    "Collaboration input changed from {} to {}; explicitly consume {key} to use it.",
                    key.reference(old), key.reference(new)
                )),
                (_, Availability::Current(new)) => summaries.push(format!(
                    "Collaboration input {} is available; explicitly consume {key} to use it.",
                    key.reference(new)
                )),
                (None, Availability::Waiting) => {}
                (_, Availability::Waiting) => summaries.push(format!(
                    "Collaboration input {key} no longer has a current revision; waiting for its producer."
                )),
                (_, Availability::Blocked) => summaries.push(format!(
                    "Collaboration input {key} is blocked; its producer cannot publish a current revision."
                )),
            }
        }
        summaries
    }

    pub(in crate::agent) fn status(&self, id: &str) -> Value {
        let Some(number) = task_number(id) else {
            return Value::Null;
        };
        let Ok(state) = self.lock() else {
            return Value::Null;
        };
        let Some(job) = state.jobs.get(&number) else {
            return Value::Null;
        };
        let mut snapshot = Snapshot::new(&state);
        let (mut waiting, mut stale, mut unconsumed, mut blocked, mut outputs) =
            (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
        for (key, input) in &job.inputs {
            let current = snapshot.availability(key);
            if input
                .pin
                .is_some_and(|pin| current != Availability::Current(pin))
                || current == Availability::Blocked
            {
                stale.push(key.to_string());
            }
            match current {
                Availability::Waiting => waiting.push(key.to_string()),
                Availability::Blocked => blocked.push(key.to_string()),
                Availability::Current(_) if input.pin.is_none() => unconsumed.push(key.to_string()),
                Availability::Current(_) => {}
            }
        }
        for name in job.outputs.keys() {
            let key = Key {
                producer: number,
                name: name.clone(),
            };
            if let Availability::Current(revision) = snapshot.availability(&key) {
                outputs.push(key.reference(revision));
            }
        }
        json!({"waiting": waiting, "stale": stale, "unconsumed": unconsumed, "blocked": blocked, "outputs": outputs})
    }

    pub(in crate::agent) fn lock_current(&self, id: &str) -> Result<Current<'_>, String> {
        let guard = self.lock()?;
        Snapshot::new(&guard).current_pins(id)?;
        Ok(Current { _guard: guard })
    }
}

impl State {
    fn open_number(&self, id: &str) -> Result<u64, String> {
        let number = task_number(id).ok_or_else(|| format!("unknown collaboration job {id}"))?;
        let job = self
            .jobs
            .get(&number)
            .ok_or_else(|| format!("unknown collaboration job {id}"))?;
        if job.phase != Phase::Open {
            return Err(format!("collaboration job {id} has settled"));
        }
        Ok(number)
    }

    fn publish(&mut self, id: &str, name: &str, data: Vec<u8>) -> Result<Value, String> {
        let producer = self.open_number(id)?;
        let inputs = Snapshot::new(self).current_pins(id)?;
        let job = self.jobs.get_mut(&producer).expect("job still tracked");
        if job.outputs.len() == MAX_NAMES && !job.outputs.contains_key(name) {
            return Err(format!(
                "at most {MAX_NAMES} output names per job are allowed"
            ));
        }
        let revisions = job.outputs.entry(name.into()).or_default();
        let number = revisions
            .back()
            .map_or(Some(1), |last| last.number.checked_add(1))
            .ok_or("collaboration revision limit reached")?;
        let key = Key {
            producer,
            name: name.into(),
        };
        let result = json!({"ref": key.reference(number), "inputs": references(&inputs)});
        if revisions.len() == KEEP_REVISIONS {
            revisions.pop_front();
        }
        revisions.push_back(Revision {
            number,
            data,
            inputs,
        });
        Ok(result)
    }

    fn consume(&mut self, id: &str, key: &Key, exact: Option<u64>) -> Result<Value, String> {
        let worker = if id == PARENT {
            None
        } else {
            let number = self.open_number(id)?;
            let input = self.jobs[&number]
                .inputs
                .get(key)
                .ok_or_else(|| format!("collaboration input {key} was not declared by {id}"))?;
            Some((number, input.pin))
        };
        let available = Snapshot::new(self).availability(key);
        let number = match (exact, available) {
            (Some(number), _) | (None, Availability::Current(number)) => number,
            (None, Availability::Waiting) => {
                return Err(format!(
                    "collaboration input {key} is waiting for a current revision"
                ));
            }
            (None, Availability::Blocked) => {
                return Err(format!(
                    "collaboration input {key} is blocked and has no current revision"
                ));
            }
        };
        let revision = self
            .jobs
            .get(&key.producer)
            .and_then(|job| job.outputs.get(&key.name))
            .and_then(|revisions| revisions.iter().find(|revision| revision.number == number))
            .ok_or_else(|| {
                format!(
                    "collaboration revision {} is not retained",
                    key.reference(number)
                )
            })?;
        let historical = available != Availability::Current(number);
        let data: Value =
            serde_json::from_slice(&revision.data).map_err(|error| error.to_string())?;
        let mut result = json!({"ref": key.reference(number), "data": data, "inputs": references(&revision.inputs), "historical": historical});
        if !historical && let Some((worker, old_pin)) = worker {
            if let Some(old_pin) = old_pin.filter(|old_pin| *old_pin != number) {
                result["prior_ref"] = Value::String(key.reference(old_pin));
            }
            self.jobs
                .get_mut(&worker)
                .expect("job still tracked")
                .inputs
                .get_mut(key)
                .expect("input still declared")
                .pin = Some(number);
        }
        Ok(result)
    }
}

fn references(pins: &Pins) -> Vec<String> {
    pins.iter().map(|(key, &pin)| key.reference(pin)).collect()
}

// Memoize freshness for one observation. Shared ancestors in the input graph are evaluated once;
// registration guarantees recursive edges always point to a lower, earlier job number.
struct Snapshot<'a> {
    state: &'a State,
    cache: BTreeMap<Key, Availability>,
}

impl<'a> Snapshot<'a> {
    fn new(state: &'a State) -> Self {
        Self {
            state,
            cache: BTreeMap::new(),
        }
    }

    fn availability(&mut self, key: &Key) -> Availability {
        if let Some(&availability) = self.cache.get(key) {
            return availability;
        }
        let availability = self.evaluate(key);
        self.cache.insert(key.clone(), availability);
        availability
    }

    fn evaluate(&mut self, key: &Key) -> Availability {
        let Some(job) = self
            .state
            .jobs
            .get(&key.producer)
            .filter(|job| job.phase != Phase::Failed)
        else {
            return Availability::Blocked;
        };
        if let Some(latest) = job.outputs.get(&key.name).and_then(VecDeque::back)
            && latest
                .inputs
                .iter()
                .all(|(input, &pin)| self.availability(input) == Availability::Current(pin))
        {
            return Availability::Current(latest.number);
        }
        if job.phase == Phase::Open
            && !job
                .inputs
                .keys()
                .any(|input| self.availability(input) == Availability::Blocked)
        {
            Availability::Waiting
        } else {
            Availability::Blocked
        }
    }

    fn current_pins(&mut self, id: &str) -> Result<Pins, String> {
        let job = task_number(id)
            .and_then(|number| self.state.jobs.get(&number))
            .ok_or_else(|| format!("unknown collaboration job {id}"))?;
        if job.phase == Phase::Failed {
            return Err(format!("collaboration job {id} failed"));
        }
        job.inputs
            .iter()
            .map(|(key, input)| match (input.pin, self.availability(key)) {
                (Some(pin), Availability::Current(number)) if pin == number => {
                    Ok((key.clone(), pin))
                }
                (_, Availability::Blocked) => Err(format!(
                    "collaboration input {key} is blocked and has no current revision"
                )),
                (_, Availability::Waiting) => Err(format!(
                    "collaboration input {key} is waiting for a current revision"
                )),
                (Some(pin), Availability::Current(_)) => Err(format!(
                    "collaboration input {} is stale; explicitly consume {key} again",
                    key.reference(pin)
                )),
                (None, Availability::Current(_)) => Err(format!(
                    "explicitly consume collaboration input {key} first"
                )),
            })
            .collect()
    }
}

#[cfg(test)]
mod tests;
