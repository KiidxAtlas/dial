//! Strict validation of model-produced tool-call arguments against the offered JSON schema.
//!
//! This is the deterministic, model-independent check that makes a repaired tool call usable as a
//! training example: the call form is either valid under the schema we advertised or it is not.
use serde_json::Value;

/// Validate `args` against an OpenAI function `parameters` object (the subset dial emits:
/// object properties of type string/integer/number/boolean, `required`, `minimum`, and
/// `additionalProperties: false`).
pub fn validate(parameters: &Value, args: &Value) -> Result<(), String> {
    let result = if !args.is_object() {
        Err("tool arguments must be a JSON object".into())
    } else {
        super::schema::validate(parameters, args)
    };
    result.map_err(|e: String| {
        let mut error = if e.contains("below the minimum") {
            format!("{e}; value must be >= minimum")
        } else {
            e
        };
        if args.as_object().is_some_and(serde_json::Map::is_empty)
            && error.contains("missing required")
        {
            error.push_str(" (empty `{}` arguments often mean the tool call was truncated at the output token limit; split large patches or writes into smaller calls)");
        }
        if let Some(hint) = unknown_key_suggestions(parameters, args) {
            error.push_str(&format!(" ({hint})"));
        }
        let guide = argument_guide(parameters);
        if guide.is_empty() {
            error
        } else {
            format!("{error}{GUIDE_SEPARATOR}{guide}")
        }
    })
}

/// Diagnostic only, after validation failed. Report declared fields, never copy caller values
/// or invented keys into structured data. No branch selection or speculative defaulting.
pub fn field_problem(schema: &Value, args: &Value) -> Option<Value> {
    let fields = schema["properties"].as_object()?;
    let supplied = args.as_object()?;
    let missing = schema["required"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .find(|key| fields.contains_key(*key) && !supplied.contains_key(*key));
    if let Some(field) = missing {
        return Some(serde_json::json!({"field":field,"cause":"missing_required",
            "expected":fields[field]["type"],"next":"supply_required_field"}));
    }
    for (field, value) in supplied {
        if let Some(expected) = fields.get(field).and_then(|sub| sub["type"].as_str())
            && !super::schema::is_type(expected, value)
        {
            return Some(serde_json::json!({"field":field,"cause":"wrong_type",
                "expected":expected,"next":"use_declared_json_type"}));
        }
    }
    None
}

/// Joins the problem to its short argument guide in a [`validate`] error. A caller that shows the
/// full parameter list instead splits here, so the model reads one field list, not two.
pub const GUIDE_SEPARATOR: &str = ". Argument guide: ";

fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut curr = vec![0; b.len() + 1];
    for (i, &ac) in a.iter().enumerate() {
        curr[0] = i + 1;
        for (j, &bc) in b.iter().enumerate() {
            let cost = usize::from(ac != bc);
            curr[j + 1] = (prev[j + 1] + 1).min(curr[j] + 1).min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[b.len()]
}

fn normalized_key(key: &str) -> String {
    key.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

fn unknown_key_suggestions(parameters: &Value, args: &Value) -> Option<String> {
    let properties = parameters.get("properties").and_then(Value::as_object)?;
    let object = args.as_object()?;
    let mut hints = Vec::new();
    for key in object.keys() {
        if properties.contains_key(key) {
            continue;
        }
        let key_norm = normalized_key(key);
        let best = properties
            .keys()
            .filter_map(|candidate| {
                let cand_norm = normalized_key(candidate);
                let dist = edit_distance(&key_norm, &cand_norm);
                let max_dist = if cand_norm.len() <= 4 { 1 } else { 2 };
                (dist <= max_dist).then_some((dist, candidate.as_str()))
            })
            .min_by_key(|(dist, _)| *dist);
        if let Some((_, candidate)) = best {
            hints.push(format!("did you mean `{candidate}` instead of `{key}`?"));
            if hints.len() >= 3 {
                break;
            }
        }
    }
    (!hints.is_empty()).then(|| hints.join("; "))
}

/// Describe the offered form without echoing submitted values or inventing an executable call.
fn argument_guide(parameters: &Value) -> String {
    let Some(properties) = parameters.get("properties").and_then(Value::as_object) else {
        return String::new();
    };
    let required = parameters.get("required").and_then(Value::as_array);
    let mut fields = Vec::new();
    for (name, schema) in properties.iter().take(12) {
        let mandatory = required.is_some_and(|items| {
            items
                .iter()
                .any(|item| item.as_str() == Some(name.as_str()))
        });
        let name = name.chars().take(64).collect::<String>();
        let kind = schema
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("JSON value");
        let kind = kind.chars().take(24).collect::<String>();
        let enum_hint = schema
            .get("enum")
            .and_then(Value::as_array)
            .filter(|values| !values.is_empty())
            .map(|values| {
                let shown: Vec<String> = values.iter().take(6).map(Value::to_string).collect();
                let mut text = shown.join("|");
                if values.len() > 6 {
                    text.push_str("|…");
                }
                if text.len() > 80 {
                    text.truncate(text.floor_char_boundary(80));
                    text.push('…');
                }
                format!(" [{text}]")
            })
            .unwrap_or_default();
        fields.push(format!(
            "{name}: {kind}{enum_hint} ({})",
            if mandatory { "required" } else { "optional" }
        ));
    }
    if properties.len() > 12 {
        fields.push("… more fields in the offered schema".into());
    }
    format!(
        "{}. Use the offered field names and JSON types; do not guess missing values",
        fields.join(", ")
    )
}

/// Remove `description` from every property schema (recursively through nested objects and array
/// items), keeping names, types, enums, bounds and required lists. The tool description stays.
pub fn strip_property_descriptions(parameters: &mut Value) {
    let Some(object) = parameters.as_object_mut() else {
        return;
    };
    if let Some(Value::Object(properties)) = object.get_mut("properties") {
        for property in properties.values_mut() {
            if let Some(property) = property.as_object_mut() {
                property.remove("description");
            }
            strip_property_descriptions(property);
        }
    }
    if let Some(items) = object.get_mut("items") {
        if let Some(items) = items.as_object_mut() {
            items.remove("description");
        }
        strip_property_descriptions(items);
    }
}

/// Every top-level parameter with its type, enum values, required status and explanation, for a
/// call whose arguments did not fit. Bounded so one error cannot flood the context.
pub fn parameter_help(parameters: &Value) -> String {
    const MAX_BYTES: usize = 4096;
    let Some(properties) = parameters.get("properties").and_then(Value::as_object) else {
        return String::new();
    };
    let required = parameters.get("required").and_then(Value::as_array);
    let mut lines = Vec::new();
    for (name, schema) in properties {
        let mut line = format!(
            "- {name} ({}{})",
            schema
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or("JSON value"),
            if required.is_some_and(|items| items.iter().any(|item| item == name)) {
                ", required"
            } else {
                ""
            }
        );
        if let Some(values) = schema.get("enum").and_then(Value::as_array) {
            let values: Vec<String> = values.iter().map(Value::to_string).collect();
            line.push_str(&format!(" one of {}", values.join("|")));
        }
        if let Some(text) = schema.get("description").and_then(Value::as_str) {
            line.push_str(&format!(": {text}"));
        }
        lines.push(line);
    }
    let mut help = format!("Parameters:\n{}", lines.join("\n"));
    if help.len() > MAX_BYTES {
        help.truncate(help.floor_char_boundary(MAX_BYTES));
        help.push_str("\n…");
    }
    help
}

/// Whitespace-separated words with simple `'...'` / `"..."` quoting and backslash escapes.
pub fn split_words(s: &str) -> Vec<String> {
    let (mut words, mut cur, mut quote, mut in_word) =
        (Vec::new(), String::new(), None::<char>, false);
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), c) => cur.push(c),
            (None, '"' | '\'') => {
                quote = Some(c);
                in_word = true;
            }
            (None, '\\') => {
                if let Some(n) = chars.next() {
                    cur.push(n);
                    in_word = true;
                }
            }
            (None, c) if c.is_whitespace() => {
                if in_word {
                    words.push(std::mem::take(&mut cur));
                    in_word = false;
                }
            }
            (None, c) => {
                cur.push(c);
                in_word = true;
            }
        }
    }
    if in_word {
        words.push(cur);
    }
    words
}

/// Words of typed prose arguments (slash commands): like [`split_words`], but forgiving of ordinary
/// text. A quote groups words only when it starts a word and is closed later, so `don't` keeps
/// its apostrophe; a backslash escapes only a quote, a backslash or whitespace, so `C:\dir` and
/// `a\b` are kept as typed.
pub fn split_prose_words(s: &str) -> Vec<String> {
    let (mut words, mut cur, mut quote, mut in_word) =
        (Vec::new(), String::new(), None::<char>, false);
    let mut chars = s.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(q), '\\') if chars.peek().is_some_and(|&(_, n)| n == q || n == '\\') => {
                if let Some((_, next)) = chars.next() {
                    cur.push(next);
                }
            }
            (Some(_), c) => cur.push(c),
            (None, '"' | '\'') if !in_word && s[at + 1..].contains(c) => {
                quote = Some(c);
                in_word = true;
            }
            (None, '\\') => {
                match chars.peek() {
                    Some(&(_, next))
                        if next == '"' || next == '\'' || next == '\\' || next.is_whitespace() =>
                    {
                        cur.push(next);
                        chars.next();
                    }
                    _ => cur.push('\\'),
                }
                in_word = true;
            }
            (None, c) if c.is_whitespace() => {
                if in_word {
                    words.push(std::mem::take(&mut cur));
                    in_word = false;
                }
            }
            (None, c) => {
                cur.push(c);
                in_word = true;
            }
        }
    }
    if in_word {
        words.push(cur);
    }
    words
}

#[cfg(test)]
mod tests;
