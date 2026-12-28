//! Adapts tool schemas to the JSON Schema subset a provider accepts.
//!
//! Providers do not publish their subset in a form a client can query; they answer HTTP 400 for the
//! whole request instead. After such a refusal the request copy of the schemas is simplified in a
//! fixed order: drop the keywords the refusal names, then keep only basic types and descriptions,
//! then leave out the one tool the provider identified. What worked is remembered per endpoint and
//! model.
//!
//! Only the request copy changes. Dispatch validates every call against the authored schema, so a
//! simpler offer can cost a corrected call but never admits invalid arguments.
use crate::config::settings_store::{locked, write_private};
use crate::llm::{Chat, HttpError, tool_offer::widen_combinator_property};
use anyhow::Result;
use dial_core::runtime::clock::unix_secs;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

const CACHE_VERSION: u32 = 1;
const MAX_ENTRIES: usize = 256;
/// Forget a fit after this long, so a provider that widens its subset gets full schemas again.
const MAX_AGE_SECS: u64 = 30 * 24 * 60 * 60;
/// Adapted retries one request may spend.
const MAX_STEPS: usize = 4;
/// Schema nodes visited per tool; bounds `$ref` expansion.
const MAX_NODES: usize = 4096;

/// Keywords that can be removed on their own. `const` becomes a one-value `enum`.
const REMOVABLE: &[&str] = &[
    "$comment",
    "$id",
    "$schema",
    "additionalProperties",
    "const",
    "contains",
    "contentEncoding",
    "contentMediaType",
    "default",
    "dependencies",
    "dependentRequired",
    "dependentSchemas",
    "deprecated",
    "else",
    "examples",
    "exclusiveMaximum",
    "exclusiveMinimum",
    "format",
    "if",
    "maxItems",
    "maxLength",
    "maxProperties",
    "maximum",
    "minItems",
    "minLength",
    "minProperties",
    "minimum",
    "multipleOf",
    "not",
    "pattern",
    "patternProperties",
    "propertyNames",
    "readOnly",
    "then",
    "title",
    "unevaluatedItems",
    "unevaluatedProperties",
    "uniqueItems",
    "writeOnly",
];

/// The text of a refusal that is about tool schemas; `None` for any other failure.
pub(in crate::llm) fn rejection(status: u16, text: &str) -> Option<String> {
    if !matches!(status, 400 | 422) {
        return None;
    }
    let lower = text.to_ascii_lowercase();
    let mentions = |needles: &[&str]| needles.iter().any(|needle| lower.contains(needle));
    // Output-format schemas and refused model calls are different faults.
    if mentions(&[
        "response_format",
        "response_schema",
        "responseschema",
        "text.format",
        "output_config",
        "output_format",
        "tool_use_failed",
        "tool call validation",
    ]) {
        return None;
    }
    mentions(&[
        "invalid schema for function",
        "invalid_function_parameters",
        "function.parameters",
        "function parameters",
        "function schema",
        "function_declarations",
        "functiondeclarations",
        "parametersjsonschema",
        "input_schema",
        "inputschema",
        "tool schema",
        "tool parameters",
        "schema for tool",
        "property schema",
        "standard_violation",
        "failed to parse grammar",
    ])
    .then(|| text.to_owned())
}

/// How one endpoint and model needs its tool schemas changed. The default sends them as authored.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Fit {
    #[serde(default)]
    dropped: BTreeSet<String>,
    #[serde(default)]
    basic: bool,
    /// Tool name to the digest of the refused schema: a changed schema is offered again.
    #[serde(default)]
    omitted: BTreeMap<String, String>,
}

impl Fit {
    fn omits(&self, tool: &Value) -> bool {
        name(tool).is_some_and(|name| {
            self.omitted
                .get(name)
                .is_some_and(|seen| *seen == digest(tool))
        })
    }

    fn tools(&self, tools: &[Value]) -> Vec<Value> {
        tools
            .iter()
            .filter(|tool| !self.omits(tool))
            .map(|tool| {
                let mut tool = tool.clone();
                let function = function_mut(&mut tool);
                if function["parameters"].is_object() {
                    if self.basic {
                        function["parameters"] = basic(&function["parameters"]);
                        if let Some(function) = function.as_object_mut() {
                            function.retain(|key, _| key != "strict");
                        }
                    } else {
                        drop_keywords(&mut function["parameters"], &self.dropped);
                    }
                }
                tool
            })
            .collect()
    }

    fn describe(&self) -> Vec<String> {
        let mut lines = Vec::new();
        if self.basic {
            lines.push("reduced to basic types and descriptions".to_owned());
        } else if !self.dropped.is_empty() {
            lines.push(format!("removed {}", list(&self.dropped)));
        }
        if !self.omitted.is_empty() {
            lines.push(format!("left out tool {}", list(self.omitted.keys())));
        }
        lines
    }
}

fn list<'a>(items: impl IntoIterator<Item = &'a String>) -> String {
    items
        .into_iter()
        .map(|item| format!("`{item}`"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The fit one logical request uses, advanced by each schema refusal.
#[derive(Default)]
pub(in crate::llm) struct Attempt {
    user_dir: Option<PathBuf>,
    key: String,
    model: String,
    fit: Fit,
    steps: usize,
}

impl Attempt {
    /// Start from what this endpoint and model last accepted.
    pub(in crate::llm) fn load(user_dir: Option<&Path>, url: &str, model: &str) -> Self {
        let key = dial_core::sha256_hex(
            json!(["dial-schema-fit-v1", url, model])
                .to_string()
                .as_bytes(),
        );
        Self {
            fit: lookup(user_dir, &key).unwrap_or_default(),
            user_dir: user_dir.map(Path::to_owned),
            key,
            model: model.to_owned(),
            steps: 0,
        }
    }

    /// The request with adapted schemas; `None` when it is sent as authored.
    pub(in crate::llm) fn apply(&self, chat: &Chat) -> Option<Chat> {
        if self.fit == Fit::default() || chat.tools.is_empty() {
            return None;
        }
        let tools = self.fit.tools(&chat.tools);
        (tools != chat.tools).then(|| Chat {
            tools,
            ..chat.clone()
        })
    }

    /// Strict function calling adds the keywords basic schemas exist to avoid.
    pub(in crate::llm) fn is_basic(&self) -> bool {
        self.fit.basic
    }

    pub(in crate::llm) fn describe(&self) -> Vec<String> {
        self.fit.describe()
    }

    /// Tools of this request that are not offered.
    pub(in crate::llm) fn omitted(&self, chat: &Chat) -> Vec<String> {
        chat.tools
            .iter()
            .filter(|tool| self.fit.omits(tool))
            .filter_map(|tool| name(tool).map(str::to_owned))
            .collect()
    }

    /// Choose the next simplification after `error`. `sent` is the `tools` value of the refused
    /// wire body, which is what a provider's tool index refers to. Returns the notice to show, or
    /// `None` when the failure is not a schema refusal or nothing is left to change.
    pub(in crate::llm) fn advance(
        &mut self,
        error: &anyhow::Error,
        chat: &Chat,
        sent: Option<&Value>,
    ) -> Option<String> {
        let text = error
            .downcast_ref::<HttpError>()?
            .schema_rejection
            .as_deref()?;
        if self.steps >= MAX_STEPS || chat.tools.is_empty() {
            return None;
        }
        let current = self.fit.tools(&chat.tools);
        let notice = if let Some((next, named)) = self.without_named(text, chat, &current) {
            self.fit = next;
            format!(
                "Provider rejected the tool schemas; retrying without {}",
                list(&named)
            )
        } else if let Some(next) = self.with_basic(chat, &current) {
            self.fit = next;
            "Provider rejected the tool schemas; retrying with basic types and descriptions"
                .to_owned()
        } else {
            let refused = refused_tool(text, &current, sent)?;
            // An empty offer would change what the request asks for.
            if current.len() < 2 {
                return None;
            }
            let authored = chat
                .tools
                .iter()
                .find(|tool| name(tool) == Some(refused.as_str()))?;
            self.fit.omitted.insert(refused.clone(), digest(authored));
            format!(
                "Provider rejected the schema of tool `{refused}` even in basic form; retrying without that tool. It is unavailable with this model until its schema changes"
            )
        };
        self.steps += 1;
        Some(notice)
    }

    fn without_named(
        &self,
        text: &str,
        chat: &Chat,
        current: &[Value],
    ) -> Option<(Fit, BTreeSet<String>)> {
        if self.fit.basic || self.steps > 0 {
            return None;
        }
        let named: BTreeSet<_> = named_keywords(text)
            .difference(&self.fit.dropped)
            .cloned()
            .collect();
        let mut next = self.fit.clone();
        next.dropped.extend(named.iter().cloned());
        (!named.is_empty() && next.tools(&chat.tools) != current).then_some((next, named))
    }

    fn with_basic(&self, chat: &Chat, current: &[Value]) -> Option<Fit> {
        if self.fit.basic {
            return None;
        }
        let next = Fit {
            basic: true,
            ..self.fit.clone()
        };
        (next.tools(&chat.tools) != current).then_some(next)
    }

    /// Save a fit this request had to discover. Call only after the provider accepted it.
    pub(in crate::llm) fn remember(&mut self) -> Result<()> {
        if self.steps == 0 {
            return Ok(());
        }
        self.steps = 0;
        let entry = Entry {
            model: self.model.clone(),
            fit: self.fit.clone(),
            checked_at: unix_secs(),
        };
        PROCESS
            .lock()
            .insert((self.user_dir.clone(), self.key.clone()), entry.clone());
        match &self.user_dir {
            Some(user_dir) => save(user_dir, &self.key, entry),
            None => Ok(()),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Entry {
    model: String,
    fit: Fit,
    checked_at: u64,
}

impl Entry {
    fn fresh(&self) -> bool {
        unix_secs().saturating_sub(self.checked_at) < MAX_AGE_SECS
    }
}

#[derive(Default, Serialize, Deserialize)]
struct CacheFile {
    version: u32,
    #[serde(default)]
    entries: BTreeMap<String, Entry>,
}

type ProcessKey = (Option<PathBuf>, String);

/// Fits found by this process: the only memory for a backend without a user directory, and still
/// effective when the saved file cannot be written.
static PROCESS: LazyLock<Mutex<HashMap<ProcessKey, Entry>>> = LazyLock::new(Mutex::default);

fn lookup(user_dir: Option<&Path>, key: &str) -> Option<Fit> {
    let known = PROCESS
        .lock()
        .get(&(user_dir.map(Path::to_owned), key.to_owned()))
        .cloned();
    known
        .or_else(|| read(&cache_path(user_dir?)).entries.remove(key))
        .filter(Entry::fresh)
        .map(|entry| entry.fit)
}

fn cache_path(user_dir: &Path) -> PathBuf {
    crate::config::paths::tool_schema_fits_file(user_dir)
}

/// An unreadable or foreign-version cache is empty: the next refusal rebuilds it.
fn read(path: &Path) -> CacheFile {
    crate::platform::atomic::read_private(path)
        .ok()
        .flatten()
        .and_then(|bytes| serde_json::from_slice::<CacheFile>(&bytes).ok())
        .filter(|file| file.version == CACHE_VERSION)
        .unwrap_or_default()
}

fn save(user_dir: &Path, key: &str, entry: Entry) -> Result<()> {
    let path = cache_path(user_dir);
    let _lock = locked(&path)?;
    let mut file = read(&path);
    file.version = CACHE_VERSION;
    file.entries.retain(|_, entry| entry.fresh());
    file.entries.insert(key.to_owned(), entry);
    while file.entries.len() > MAX_ENTRIES {
        let Some(oldest) = file
            .entries
            .iter()
            .min_by_key(|(_, entry)| entry.checked_at)
            .map(|(key, _)| key.clone())
        else {
            break;
        };
        file.entries.remove(&oldest);
    }
    write_private(&path, &serde_json::to_vec(&file)?)
}

fn function_mut(tool: &mut Value) -> &mut Value {
    if tool["function"].is_object() {
        &mut tool["function"]
    } else {
        tool
    }
}

fn name(tool: &Value) -> Option<&str> {
    tool["function"]["name"]
        .as_str()
        .or_else(|| tool["name"].as_str())
}

fn digest(tool: &Value) -> String {
    let parameters = tool["function"]
        .get("parameters")
        .unwrap_or(&tool["parameters"]);
    dial_core::sha256_hex(parameters.to_string().as_bytes())
}

/// Removable keywords the refusal quotes, labels as a keyword or ends a schema path with. A
/// property that merely shares a keyword's name (`properties/pattern`) is not one.
fn named_keywords(text: &str) -> BTreeSet<String> {
    REMOVABLE
        .iter()
        .filter(|keyword| {
            text.match_indices(**keyword).any(|(at, _)| {
                let (before, after) = (&text[..at], &text[at + keyword.len()..]);
                let quoted = ['"', '\'', '`']
                    .iter()
                    .any(|quote| before.ends_with(*quote) && after.starts_with(*quote))
                    // A JSON key of the error body itself.
                    && !after.starts_with("\":");
                let labelled = (before.ends_with("keyword ") || before.ends_with("keyword: "))
                    && !after.starts_with(|c: char| c.is_ascii_alphanumeric());
                let path_end = before.ends_with(['/', '.'])
                    && !before.ends_with("properties/")
                    && !before.ends_with("properties.")
                    && after.starts_with([':', '"', '\'', '`']);
                quoted || labelled || path_end
            })
        })
        .map(|keyword| (*keyword).to_owned())
        .collect()
}

/// The offered tool a refusal identifies, by quoted name or by its index in the sent body.
fn refused_tool(text: &str, tools: &[Value], sent: Option<&Value>) -> Option<String> {
    let offered = |wanted: &str| tools.iter().any(|tool| name(tool) == Some(wanted));
    let quoted = tools.iter().filter_map(name).find(|name| {
        ['"', '\'', '`']
            .iter()
            .any(|quote| text.contains(&format!("{quote}{name}{quote}")))
    });
    if let Some(name) = quoted {
        return Some(name.to_owned());
    }
    static INDEX: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"(?i)(?:tools|function_?declarations)[.\[/](\d+)").expect("static regex")
    });
    let mut node = sent?;
    for captures in INDEX.captures_iter(text) {
        let index: usize = captures[1].parse().ok()?;
        let items = ["tools", "functionDeclarations"]
            .iter()
            .find_map(|key| node.get(key))
            .unwrap_or(node);
        node = items.get(index)?;
        if let Some(name) = name(node).filter(|name| offered(name)) {
            return Some(name.to_owned());
        }
    }
    None
}

/// Remove `dropped` at every schema position. Removal relaxes a schema except under `not` and
/// `if`, where it would forbid more, so an affected one is removed whole.
fn drop_keywords(schema: &mut Value, dropped: &BTreeSet<String>) {
    let Some(schema) = schema.as_object_mut() else {
        return;
    };
    if dropped.contains("const")
        && let Some(value) = schema.get("const").cloned()
    {
        schema.insert("enum".into(), json!([value]));
    }
    let affected =
        |key: &str| dropped.contains(key) || schema.get(key).is_some_and(|v| uses(v, dropped));
    let without_not = affected("not");
    let without_condition = affected("if") || dropped.contains("then") || dropped.contains("else");
    schema.retain(|key, _| match key.as_str() {
        "not" => !without_not,
        "if" | "then" | "else" => !without_condition,
        key => !dropped.contains(key),
    });
    for (keyword, value) in schema {
        match (keyword.as_str(), value) {
            (
                "properties" | "patternProperties" | "$defs" | "definitions" | "dependentSchemas",
                Value::Object(schemas),
            ) => schemas
                .values_mut()
                .for_each(|schema| drop_keywords(schema, dropped)),
            ("anyOf" | "oneOf" | "allOf" | "prefixItems" | "items", Value::Array(schemas)) => {
                schemas
                    .iter_mut()
                    .for_each(|schema| drop_keywords(schema, dropped));
            }
            (
                "items"
                | "additionalProperties"
                | "contains"
                | "propertyNames"
                | "then"
                | "else"
                | "unevaluatedItems"
                | "unevaluatedProperties",
                schema,
            ) => drop_keywords(schema, dropped),
            _ => {}
        }
    }
}

fn uses(value: &Value, keywords: &BTreeSet<String>) -> bool {
    match value {
        Value::Object(object) => object
            .iter()
            .any(|(key, value)| keywords.contains(key) || uses(value, keywords)),
        Value::Array(items) => items.iter().any(|value| uses(value, keywords)),
        _ => false,
    }
}

/// `parameters` using only `type`, `description`, `properties`, `required`, `items` and string
/// `enum`: the subset every tool-calling provider is expected to take.
pub(in crate::llm) fn basic(parameters: &Value) -> Value {
    let mut flattener = Flattener {
        root: parameters,
        references: Vec::new(),
        nodes: MAX_NODES,
    };
    let flat = flattener.flatten(parameters);
    let mut out = Map::new();
    out.insert("type".into(), json!("object"));
    for key in ["description", "properties", "required"] {
        if let Some(value) = flat.get(key) {
            out.insert(key.into(), value.clone());
        }
    }
    out.entry("properties").or_insert_with(|| json!({}));
    Value::Object(out)
}

struct Flattener<'a> {
    root: &'a Value,
    /// `$ref` targets being expanded; a cycle ends as an unconstrained value.
    references: Vec<&'a str>,
    nodes: usize,
}

impl<'a> Flattener<'a> {
    fn flatten(&mut self, schema: &'a Value) -> Map<String, Value> {
        let mut out = Map::new();
        let Some(schema) = schema.as_object() else {
            return out;
        };
        let Some(left) = self.nodes.checked_sub(1) else {
            return out;
        };
        self.nodes = left;

        // Every branch of `all` applies at once; `any` holds alternatives.
        let mut all = Vec::new();
        if let Some(reference) = schema.get("$ref").and_then(Value::as_str)
            && !self.references.contains(&reference)
            && let Some(target) = reference
                .strip_prefix('#')
                .and_then(|pointer| self.root.pointer(pointer))
        {
            self.references.push(reference);
            all.push(self.flatten(target));
            self.references.pop();
        }
        all.extend(self.branches(schema, "allOf"));
        let mut any = self.branches(schema, "anyOf");
        any.extend(self.branches(schema, "oneOf"));

        let mut properties: Map<String, Value> = Map::new();
        for (name, property) in schema
            .get("properties")
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
            .filter(|(_, property)| **property != Value::Bool(false))
        {
            properties.insert(name.clone(), Value::Object(self.flatten(property)));
        }
        merge_properties(&mut properties, &all, &any);

        let mut required = names(schema.get("required"));
        for branch in &all {
            required.extend(names(branch.get("required")));
        }
        if let Some((first, rest)) = any.split_first() {
            let mut common = names(first.get("required"));
            for branch in rest {
                let these = names(branch.get("required"));
                common.retain(|name| these.contains(name));
            }
            required.extend(common);
        }
        required.retain(|name| properties.contains_key(name));

        let inherited = inherited(&all, &any);
        let values: Option<Vec<Value>> = schema
            .get("const")
            .map(|value| vec![value.clone()])
            .or_else(|| schema.get("enum").and_then(Value::as_array).cloned())
            .or_else(|| inherited.get("enum").and_then(Value::as_array).cloned())
            .map(|values| values.into_iter().filter(|v| !v.is_null()).collect());
        let kind = kind(schema.get("type"))
            .or_else(|| kind(inherited.get("type")))
            .or_else(|| (!properties.is_empty()).then(|| "object".to_owned()))
            .or_else(|| schema.contains_key("items").then(|| "array".to_owned()))
            .or_else(|| values.as_deref().and_then(common_kind));

        let mut description = schema
            .get("description")
            .or_else(|| inherited.get("description"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let strings = values
            .as_ref()
            .is_some_and(|values| !values.is_empty() && values.iter().all(Value::is_string));
        // Some providers take only string enums; the choices still reach the model as text.
        if let Some(values) = values.as_ref().filter(|v| !strings && !v.is_empty()) {
            let choices = values.iter().map(Value::to_string).collect::<Vec<_>>();
            if !description.is_empty() {
                description.push(' ');
            }
            description.push_str(&format!("One of: {}.", choices.join(", ")));
        }

        if let Some(kind) = &kind {
            out.insert("type".into(), json!(kind));
        }
        if !description.is_empty() {
            out.insert("description".into(), json!(description));
        }
        if strings && let Some(values) = values {
            out.insert("enum".into(), json!(values));
        }
        if kind.as_deref() == Some("array") {
            let items = match schema.get("items") {
                Some(items @ Value::Object(_)) => Value::Object(self.flatten(items)),
                _ => inherited.get("items").cloned().unwrap_or(json!({})),
            };
            out.insert("items".into(), items);
        }
        if kind.as_deref() == Some("object") && !properties.is_empty() {
            out.insert("properties".into(), Value::Object(properties));
            if !required.is_empty() {
                out.insert("required".into(), json!(required));
            }
        }
        out
    }

    /// Flattened branches of a combinator, without `false` and null-only alternatives.
    fn branches(
        &mut self,
        schema: &'a Map<String, Value>,
        keyword: &str,
    ) -> Vec<Map<String, Value>> {
        schema
            .get(keyword)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|branch| **branch != Value::Bool(false) && branch["type"] != "null")
            .map(|branch| self.flatten(branch))
            .collect()
    }
}

/// Add branch properties the schema does not itself describe. A name the branches describe
/// differently is widened to what they share.
fn merge_properties(
    properties: &mut Map<String, Value>,
    all: &[Map<String, Value>],
    any: &[Map<String, Value>],
) {
    let mut found: BTreeMap<&str, Vec<&Value>> = BTreeMap::new();
    for (name, property) in all
        .iter()
        .chain(any)
        .filter_map(|branch| branch.get("properties").and_then(Value::as_object))
        .flatten()
    {
        let candidates = found.entry(name).or_default();
        if !candidates.contains(&property) {
            candidates.push(property);
        }
    }
    for (name, candidates) in found {
        let described = properties
            .get(name)
            .and_then(Value::as_object)
            .is_some_and(|property| !property.is_empty());
        if !described {
            let property = match candidates.as_slice() {
                [only] => (*only).clone(),
                several => widen_combinator_property(several),
            };
            properties.insert(name.to_owned(), property);
        }
    }
}

/// `type`, `enum`, `items` and `description` a schema takes from its branches.
fn inherited(all: &[Map<String, Value>], any: &[Map<String, Value>]) -> Map<String, Value> {
    let mut out = match any {
        [] => Map::new(),
        [only] => only.clone(),
        several => {
            let several: Vec<_> = several.iter().cloned().map(Value::Object).collect();
            match widen_combinator_property(&several.iter().collect::<Vec<_>>()) {
                Value::Object(widened) => widened,
                _ => Map::new(),
            }
        }
    };
    for branch in all {
        for (key, value) in branch {
            out.entry(key.clone()).or_insert_with(|| value.clone());
        }
    }
    out
}

fn names(required: Option<&Value>) -> BTreeSet<String> {
    required
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|name| name.as_str().map(str::to_owned))
        .collect()
}

/// The one non-null type; a real union has none, which leaves the value unconstrained.
fn kind(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(kind) => Some(kind.clone()),
        Value::Array(kinds) => {
            let mut kinds = kinds
                .iter()
                .filter_map(Value::as_str)
                .filter(|kind| *kind != "null");
            let kind = kinds.next()?;
            kinds.next().is_none().then(|| kind.to_owned())
        }
        _ => None,
    }
}

fn common_kind(values: &[Value]) -> Option<String> {
    let of = |value: &Value| match value {
        Value::String(_) => Some("string"),
        Value::Bool(_) => Some("boolean"),
        Value::Number(number) if number.is_f64() => Some("number"),
        Value::Number(_) => Some("integer"),
        _ => None,
    };
    let first = of(values.first()?)?;
    values
        .iter()
        .all(|value| of(value) == Some(first))
        .then(|| first.to_owned())
}

#[cfg(test)]
mod tests;
