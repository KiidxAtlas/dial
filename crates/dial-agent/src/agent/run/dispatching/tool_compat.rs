//! Conservative, schema-directed compatibility for model tool calls.
//! Normalization never invents values or bypasses validation and authorization.
use serde_json::Value;
use std::borrow::Cow;

/// Namespace prefixes local chat templates put in front of a function name.
const NAME_PREFIXES: [&str; 5] = [
    "functions.",
    "functions/",
    "default_api.",
    "tools.",
    "tool.",
];

/// The name without a namespace prefix or a trailing `:N` call index (`functions.read:0`).
pub(in crate::agent::run) fn bare_name(name: &str) -> &str {
    bare_name_until(name, |_| false)
}

/// As above, but preserve a reserved qualified public operation such as `tools.discover`.
pub(in crate::agent::run) fn bare_name_until(name: &str, keep: impl Fn(&str) -> bool) -> &str {
    let name = name.trim();
    let mut bare = match name.rsplit_once(':') {
        Some((head, index))
            if !head.is_empty()
                && !index.is_empty()
                && index.bytes().all(|b| b.is_ascii_digit()) =>
        {
            head
        }
        _ => name,
    };
    while !keep(bare)
        && let Some(rest) = NAME_PREFIXES.iter().find_map(|p| bare.strip_prefix(p))
    {
        bare = rest;
    }
    bare
}

// Compare ASCII identifiers, not arbitrary text. Ignore single word separators, but keep
// namespace boundaries (`mcp__...`) and leading/trailing underscores significant.
fn spelling(name: &str) -> Option<impl Iterator<Item = u8> + '_> {
    let bytes = name.as_bytes();
    let valid = !bytes.is_empty()
        && bytes.len() <= 256
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'));
    valid.then(|| {
        bytes.iter().enumerate().filter_map(|(i, b)| {
            if matches!(b, b'-' | b'_') {
                let between_words = i > 0
                    && bytes[i - 1].is_ascii_alphanumeric()
                    && bytes.get(i + 1).is_some_and(u8::is_ascii_alphanumeric);
                (!between_words).then_some(b'_')
            } else {
                Some(b.to_ascii_lowercase())
            }
        })
    })
}

fn same_spelling(left: &str, right: &str) -> bool {
    spelling(left)
        .zip(spelling(right))
        .is_some_and(|(a, b)| a.eq(b))
}

fn unique<'a>(mut matches: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    let first = matches.next()?;
    matches.all(|m| m == first).then_some(first)
}

const TOOL_ALIASES: &[(&str, &str)] = &[
    ("read_file", "read"),
    ("view_file", "read"),
    ("open_file", "read"),
    ("cat", "read"),
    ("write_file", "write"),
    ("create_file", "write"),
    ("save_file", "write"),
    ("edit_file", "edit"),
    ("str_replace", "edit"),
    ("patch_file", "edit"),
    ("apply_patch", "edit"),
    ("run_command", "bash"),
    ("execute_command", "bash"),
    ("run_shell", "bash"),
    ("run_shell_command", "bash"),
    ("terminal", "bash"),
    ("shell", "bash"),
    ("search_files", "grep"),
    ("find_files", "glob"),
    ("list_files", "glob"),
    ("list_dir", "glob"),
    ("list_directory", "glob"),
    ("fetch_url", "web_fetch"),
    ("search_web", "web_search"),
];

/// Prefer real names (including after removing provider decoration). Otherwise accept a
/// spelling or known alias only when it identifies one tool in this caller's catalog.
pub(in crate::agent) fn canonical_name<'a>(name: &'a str, catalog: &[String]) -> Cow<'a, str> {
    if catalog.iter().any(|n| n == name) {
        return Cow::Borrowed(name);
    }
    let bare = bare_name(name);
    if catalog.iter().any(|n| n == bare) {
        return Cow::Borrowed(bare);
    }
    // Qualified actions resolve only to an offered backend; validation, permissions and
    // completion gates still belong to that backend.
    let action_target = match bare {
        "search.paths" => Some("glob"),
        "search.text" => Some("grep"),
        "plan.finish" => Some("finish"),
        _ => None,
    };
    if let Some(target) = action_target.filter(|target| catalog.iter().any(|n| n == *target)) {
        return Cow::Borrowed(target);
    }
    let targets = TOOL_ALIASES
        .iter()
        .filter(|(alias, _)| same_spelling(alias, bare))
        .map(|(_, target)| *target);
    let real_names = catalog
        .iter()
        .map(String::as_str)
        .filter(|n| same_spelling(n, bare));
    let found =
        unique(real_names.chain(targets.filter(|target| catalog.iter().any(|n| n == *target))));
    found.map_or(Cow::Borrowed(name), |n| Cow::Owned(n.to_owned()))
}

/// Repair `args` in place against `schema` and report whether anything changed, so the caller
/// can count repaired calls. Repairs never invent values; the validator still decides.
pub(in crate::agent) fn normalize(name: &str, schema: &Value, args: &mut Value) -> bool {
    let before = args.clone();
    normalize_in_place(name, schema, args, false);
    *args != before
}

/// Safe subset of compatibility normalization for projected public routes: renames common field
/// aliases, parses stringified integers/numbers/booleans, decodes JSON-encoded containers and
/// singleton string-array fields, without coercing numbers into strings or rewriting selector enums.
pub(in crate::agent) fn normalize_public(name: &str, schema: &Value, args: &mut Value) -> bool {
    let before = args.clone();
    normalize_in_place(name, schema, args, true);
    *args != before
}

fn tool_aliases(name: &str) -> &'static [(&'static str, &'static str)] {
    match name {
        "read" => &[
            ("file_path", "path"),
            ("filePath", "path"),
            ("filepath", "path"),
            ("filename", "path"),
            ("file_paths", "paths"),
            ("filePaths", "paths"),
            ("start_line", "offset"),
            ("startLine", "offset"),
            ("max_lines", "limit"),
            ("maxLines", "limit"),
        ],
        "write" => &[
            ("file_path", "path"),
            ("filepath", "path"),
            ("filePath", "path"),
            ("filename", "path"),
            ("text", "content"),
        ],
        "edit" => &[
            ("file_path", "path"),
            ("filePath", "path"),
            ("filepath", "path"),
            ("filename", "path"),
            ("oldString", "old_string"),
            ("newString", "new_string"),
            ("old", "old_string"),
            ("new", "new_string"),
            ("replaceAll", "replace_all"),
            ("old_string", "old"),
            ("new_string", "new"),
            ("patch", "input"),
            ("diff", "input"),
        ],
        "bash" => &[
            ("cmd", "command"),
            ("timeout_secs", "timeout"),
            ("timeoutSecs", "timeout"),
            ("checkPaths", "check_paths"),
            ("workdir", "cwd"),
            ("working_dir", "cwd"),
            ("dir", "cwd"),
            ("directory", "cwd"),
        ],
        "eval" => &[
            ("script", "code"),
            ("source", "code"),
            ("src", "code"),
            ("program", "code"),
            ("expression", "code"),
            ("expr", "code"),
            ("lang", "language"),
            ("timeout_secs", "timeout"),
            ("timeoutSecs", "timeout"),
        ],
        "verify" => &[
            ("target", "targets"),
            ("test", "targets"),
            ("tests", "targets"),
            ("files", "targets"),
        ],
        "bg" => &[
            ("cmd", "command"),
            ("timeout_secs", "timeout"),
            ("timeoutSecs", "timeout"),
            ("workdir", "cwd"),
            ("working_dir", "cwd"),
            ("dir", "cwd"),
            ("directory", "cwd"),
        ],
        "grep" => &[
            ("regex", "pattern"),
            ("query", "pattern"),
            ("include", "glob"),
            ("max_matches", "limit"),
            ("maxMatches", "limit"),
            ("case_insensitive", "ignore_case"),
            ("ignoreCase", "ignore_case"),
            ("fixed_strings", "literal"),
            ("fixedStrings", "literal"),
            ("context_lines", "context"),
            ("contextLines", "context"),
            ("file_path", "path"),
            ("filePath", "path"),
            ("filepath", "path"),
            ("dir", "path"),
            ("directory", "path"),
        ],
        "glob" => &[
            ("glob", "pattern"),
            ("file_path", "path"),
            ("filePath", "path"),
            ("filepath", "path"),
            ("dir", "path"),
            ("directory", "path"),
        ],
        "find" => &[
            ("file_path", "path"),
            ("filePath", "path"),
            ("filepath", "path"),
            ("dir", "path"),
            ("directory", "path"),
        ],
        "ast_edit" | "revert_edit" | "edit_preview" | "notebook" | "inspect" => &[
            ("file_path", "path"),
            ("filePath", "path"),
            ("filepath", "path"),
        ],
        "web_fetch" => &[("uri", "url")],
        "web_search" => &[("search_query", "query")],
        _ => &[],
    }
}

fn has_non_null(object: &serde_json::Map<String, Value>, key: &str) -> bool {
    object.get(key).is_some_and(|v| !v.is_null())
}

fn apply_aliases(effective_schema: &Value, args: &mut Value, aliases: &[(&str, &str)]) {
    if let (Some(object), Some(properties)) = (
        args.as_object_mut(),
        effective_schema["properties"].as_object(),
    ) {
        for &(alias, key) in aliases {
            if !properties.contains_key(alias)
                && properties.contains_key(key)
                && !has_non_null(object, key)
                && object.contains_key(alias)
            {
                let value = object.remove(alias).unwrap();
                object.insert(key.into(), value);
            }
        }
    }
}

/// `verify` takes test names, but models also send it one `{name, command}` shell check, which is
/// what `acceptance` declares. Move that check there, so it gets the approval of any other shell
/// check. Anything ambiguous (two checks, other fields, an `acceptance` already set) is left for
/// validation to refuse.
fn lift_verify_command(schema: &Value, args: &mut Value) {
    if schema["properties"]["acceptance"]["type"] != "object" {
        return;
    }
    let Some(object) = args.as_object_mut() else {
        return;
    };
    if has_non_null(object, "acceptance") {
        return;
    }
    let (check, targets) = match object.get("verify") {
        Some(Value::Array(entries)) => {
            let (checks, targets): (Vec<_>, Vec<_>) =
                entries.iter().cloned().partition(Value::is_object);
            let Ok([check]) = <[Value; 1]>::try_from(checks) else {
                return;
            };
            (check, targets)
        }
        Some(check @ Value::Object(_)) => (check.clone(), Vec::new()),
        _ => return,
    };
    // `allow_syntax_errors` belongs to the edit; only its default is safe to discard.
    let known = check.as_object().is_some_and(|fields| {
        fields.iter().all(|(key, value)| match key.as_str() {
            "command" => value.as_str().is_some_and(|text| !text.trim().is_empty()),
            "name" => value.is_string(),
            "allow_syntax_errors" => *value == false,
            _ => false,
        })
    });
    if !known || !check["command"].is_string() {
        return;
    }
    let name = check["name"]
        .as_str()
        .filter(|name| !name.trim().is_empty())
        .unwrap_or("check");
    object.insert(
        "acceptance".into(),
        serde_json::json!({"name": name, "command": check["command"]}),
    );
    if targets.is_empty() {
        object.remove("verify");
    } else {
        object.insert("verify".into(), Value::Array(targets));
    }
}

/// Patch text in `input` already names its files, so a separate path is redundant when it names the
/// only file the patch touches. Any disagreement is left for validation to refuse, never guessed.
fn drop_redundant_edit_path(args: &mut Value) {
    let Some(object) = args.as_object() else {
        return;
    };
    if !has_non_null(object, "input")
        || ["edits", "old_string", "new_string"]
            .iter()
            .any(|key| has_non_null(object, key))
    {
        return;
    }
    let mut paths = ["path", "file_path", "filePath", "filepath", "filename"]
        .into_iter()
        .filter(|key| has_non_null(object, key));
    let (Some(key), None) = (paths.next(), paths.next()) else {
        return;
    };
    let Some(path) = object[key].as_str().map(str::to_owned) else {
        return;
    };
    let mut without_path = args.clone();
    without_path
        .as_object_mut()
        .expect("edit arguments object")
        .remove(key);
    // Judge the patch alone: a mistake in a sibling field must keep its own error.
    let patch = serde_json::json!({"input": without_path["input"]});
    let bare = |path: &str| path.strip_prefix("./").unwrap_or(path).to_owned();
    if crate::tools::edit::editing::declared_targets(&patch).is_ok_and(|targets| {
        !targets.is_empty() && targets.iter().all(|target| bare(target) == bare(&path))
    }) {
        *args = without_path;
    }
}

fn normalize_in_place(name: &str, schema: &Value, args: &mut Value, public_route: bool) {
    // Recorded or habitual pre-rename parameter names map onto the current ones.
    crate::tools::surface::contracts::legacy_arguments(name, schema, args);
    // A computer call step given one options object means a one-element argument list.
    if name == "computer"
        && let Some(steps) = args.get_mut("chain").and_then(Value::as_array_mut)
    {
        for step_args in steps.iter_mut().filter_map(|step| step.get_mut("args")) {
            if step_args.is_object() {
                *step_args = Value::Array(vec![step_args.take()]);
            }
        }
    }
    // For `edit`, allow normalizing aliases for any supported edit grammar (Replace, Patch,
    // ApplyPatch, Hashline) even when Hashline is the default offered schema.
    let edit_alt_schema;
    let effective_schema = if name == "edit" {
        let detected =
            args.as_object()
                .map_or(crate::config::types::EditMode::default(), |object| {
                    if has_non_null(object, "edits") {
                        crate::config::types::EditMode::Patch
                    } else if has_non_null(object, "old_string")
                        || has_non_null(object, "oldString")
                        || has_non_null(object, "old")
                        || has_non_null(object, "new_string")
                        || has_non_null(object, "newString")
                        || has_non_null(object, "new")
                        || ((has_non_null(object, "path")
                            || has_non_null(object, "file_path")
                            || has_non_null(object, "filePath")
                            || has_non_null(object, "filepath")
                            || has_non_null(object, "filename"))
                            && !has_non_null(object, "input")
                            && !has_non_null(object, "patch")
                            && !has_non_null(object, "diff"))
                    {
                        crate::config::types::EditMode::Replace
                    } else {
                        crate::tools::edit::editing::effective_mode(
                            crate::config::types::EditMode::default(),
                            args,
                        )
                    }
                });
        edit_alt_schema = crate::tools::edit::editing::schema(detected);
        edit_alt_schema
            .pointer("/function/parameters")
            .unwrap_or(schema)
    } else {
        schema
    };
    let aliases = tool_aliases(name);
    // Apply aliases before `normalize_container` prunes empty undeclared fields, so deletion
    // edits (`new: ""`) and empty writes (`text: ""`) are renamed rather than dropped.
    apply_aliases(effective_schema, args, aliases);
    if !public_route {
        normalize_container(effective_schema, args);
    }
    apply_aliases(effective_schema, args, aliases);
    if name == "edit" {
        drop_redundant_edit_path(args);
    }
    if matches!(name, "edit" | "write") {
        lift_verify_command(effective_schema, args);
    }
    // Language-keyed cells are unambiguous only without another code or language field.
    if name == "eval"
        && let Some(object) = args.as_object_mut()
        && !has_non_null(object, "code")
        && !has_non_null(object, "language")
        && let Some((alias, language)) = [("python", "py"), ("js", "js")]
            .into_iter()
            .find(|(key, _)| object.get(*key).is_some_and(Value::is_string))
        && !(has_non_null(object, "python") && has_non_null(object, "js"))
        && effective_schema["properties"]["language"]["enum"]
            .as_array()
            .is_some_and(|values| values.iter().any(|value| value == language))
        && effective_schema["properties"]["code"]["type"] == "string"
        && let Some(code) = object.remove(alias)
    {
        object.insert("code".into(), code);
        object.insert("language".into(), Value::from(language));
    }
    if name == "eval"
        && let Some(language) = args.get_mut("language")
        && let Some(raw) = language.as_str()
    {
        let normalized = match raw.trim().to_ascii_lowercase().as_str() {
            "python" | "python3" | "py3" => Some("py"),
            "javascript" | "node" | "nodejs" | "ecmascript" => Some("js"),
            _ => None,
        };
        if let Some(canonical) = normalized {
            *language = Value::from(canonical);
        }
    }
    // A literal path array is an unambiguous batch. Never split a string (filenames
    // may contain commas), merge conflicting requests or bypass normal admission.
    if name == "read"
        && effective_schema["properties"]["path"]["type"] == "string"
        && effective_schema["properties"]["paths"]["type"] == "array"
        && effective_schema["properties"]["paths"]["items"]["type"] == "string"
        && let Some(object) = args.as_object_mut()
        && !has_non_null(object, "paths")
        && let Some(paths) = object.get("path").and_then(Value::as_array)
        && !paths.is_empty()
        && paths.iter().all(Value::is_string)
        && let Some(batch) = object.remove("path")
    {
        object.insert("paths".into(), batch);
    }
    // Convert `read` `{start_line/offset, end_line/endLine}` into `{offset, limit}` when unambiguous.
    if name == "read"
        && let Some(object) = args.as_object_mut()
        && !has_non_null(object, "limit")
        && effective_schema["properties"].get("limit").is_some()
        && let Some(end_key) = ["end_line", "endLine"]
            .into_iter()
            .find(|key| has_non_null(object, key))
    {
        let parse_u64 = |v: &Value| -> Option<u64> {
            v.as_u64()
                .or_else(|| v.as_str().and_then(|s| s.trim().parse::<u64>().ok()))
        };
        let start = object.get("offset").and_then(parse_u64).unwrap_or(1);
        if let Some(end) = object.get(end_key).and_then(parse_u64)
            && start >= 1
            && end >= start
            && let Some(count) = end.checked_sub(start).and_then(|d| d.checked_add(1))
        {
            object.remove(end_key);
            object.insert("limit".into(), Value::from(count));
        }
    }
    normalize_scalars(effective_schema, args, public_route);
    // Singleton strings for string-array fields are wrapped generically in `normalize_scalars`;
    // these fields also accept a value with commas, because their items never contain lists.
    let singleton_array_fields: &[&str] = match name {
        "verify" => &["targets"],
        "find" => &["keywords"],
        "read" | "git" => &["paths"],
        "edit" | "write" => &["verify"],
        "bash" => &["check_paths"],
        _ => &[],
    };
    for field in singleton_array_fields {
        if effective_schema["properties"][*field]["type"] == "array"
            && effective_schema["properties"][*field]["items"]["type"] == "string"
            && let Some(value) = args.get_mut(*field)
            && value.as_str().is_some_and(|s| !s.trim().is_empty())
        {
            let single = value.take();
            *value = Value::Array(vec![single]);
        }
    }
    if name == "bg"
        && let Some(object) = args.as_object_mut()
        && matches!(
            object.get("action").and_then(Value::as_str),
            Some("start" | "output" | "wait" | "input" | "close_stdin" | "resize" | "kill")
        )
        && !has_non_null(object, "name")
        && has_non_null(object, "job")
        && let Some(val) = object.remove("job")
    {
        object.insert("name".into(), val);
    }
    if public_route {
        return;
    }
    // This synonym means pixels, never a DOM snapshot. Don't override a declared action.
    if name == "browser"
        && let Some(action) = args.get_mut("action")
        && action
            .as_str()
            .is_some_and(|s| same_spelling(s.trim(), "capture"))
        && let Some(actions) = schema["properties"]["action"]["enum"].as_array()
        && !actions.contains(action)
        && actions.iter().any(|v| v == "screenshot")
    {
        *action = Value::from("screenshot");
    }
    // overriding conflicts or changing the schema contract.
    if name == "bg"
        && let Some(object) = args.as_object_mut()
    {
        match object.get("action").and_then(Value::as_str) {
            Some("start" | "output" | "wait" | "input" | "close_stdin" | "resize" | "kill")
                if !object.contains_key("name") && object.contains_key("job") =>
            {
                if let Some(val) = object.remove("job") {
                    object.insert("name".into(), val);
                }
            }
            Some("watch")
                if !object.contains_key("job")
                    && !object.contains_key("path")
                    && !object.contains_key("run")
                    && !object.contains_key("pid")
                    && !object.contains_key("after_secs")
                    && !object.contains_key("github_repo")
                    && object.contains_key("name") =>
            {
                if let Some(val) = object.remove("name") {
                    object.insert("job".into(), val);
                }
            }
            _ => {}
        }
    }
    // `history` / `code_history`: infer unambiguous `action` when omitted.
    if matches!(name, "history" | "code_history")
        && let Some(object) = args.as_object_mut()
        && !object.contains_key("action")
    {
        let source = object.get("source").and_then(Value::as_str);
        let inferred = if object.contains_key("query") {
            Some("search")
        } else if object.contains_key("id") {
            Some(if source == Some("sessions") {
                "session"
            } else {
                "show"
            })
        } else if source == Some("changes") || name == "code_history" {
            Some("search")
        } else if source == Some("sessions") {
            Some("sessions")
        } else {
            None
        };
        if let Some(action) = inferred {
            object.insert("action".into(), Value::from(action));
        }
    }
}

/// Applies recursively to every tool's schema, including extensions. Unknown properties, conflicting
/// aliases and out-of-range values stay errors. Edit payloads and arbitrary strings stay untouched.
fn normalize_container(schema: &Value, value: &mut Value) {
    // Only explicitly typed containers may be JSON encoded. Never reinterpret edit text/commands.
    if let Some(text) = value.as_str()
        && matches!(schema["type"].as_str(), Some("object" | "array"))
        && let Ok(decoded) = serde_json::from_str::<Value>(text)
        && ((schema["type"] == "object" && decoded.is_object())
            || (schema["type"] == "array" && decoded.is_array()))
    {
        *value = decoded;
    }
    if let Some(items) = string_list(schema, value) {
        *value = items;
    }
    normalize_keys(schema, value);
    if let (Some(object), Some(properties)) =
        (value.as_object_mut(), schema["properties"].as_object())
    {
        let closed =
            schema["additionalProperties"] == false && schema.get("patternProperties").is_none();
        object.retain(|key, child| {
            let Some(sub) = properties.get(key) else {
                // An undeclared field with no value asks for nothing, so dropping it cannot
                // change what the call does. Undeclared fields with a value stay errors.
                return !(closed && is_empty_value(child));
            };
            if !child.is_null() {
                return true;
            }
            let required = schema["required"]
                .as_array()
                .is_some_and(|keys| keys.iter().any(|k| k == key));
            let nullable_enum = sub["enum"]
                .as_array()
                .is_some_and(|values| values.iter().any(Value::is_null));
            // Unknown/union/nullable types and required values remain the validator's decision.
            required || nullable_enum || sub["type"].as_str().is_none_or(|kind| kind == "null")
        });
    }
}

fn is_empty_value(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::String(text) => text.trim().is_empty(),
        Value::Array(items) => items.is_empty(),
        Value::Object(fields) => fields.is_empty(),
        _ => false,
    }
}

/// One plain string where the schema declares a list of strings is a one-item list. A string
/// with a comma or line break may be a list that lost its brackets, so it stays an error.
fn singleton_list(schema: &Value, value: &mut Value) {
    if schema["type"] == "array"
        && schema["items"]["type"] == "string"
        && let Some(text) = value.as_str()
        && !text.trim().is_empty()
        && !text.contains([',', '\n', '\r'])
    {
        let single = value.take();
        *value = Value::Array(vec![single]);
    }
}

/// A string where the schema declares an array of strings: models send a list's JSON text without
/// its brackets (`a", "b` for `["a", "b"]`). It is decoded only when the bracketed text is a list
/// of two or more strings; any other string stays a type error rather than a guessed list.
fn string_list(schema: &Value, value: &Value) -> Option<Value> {
    let text = value.as_str()?;
    if schema["type"] != "array" || schema["items"]["type"] != "string" {
        return None;
    }
    serde_json::from_str::<Vec<String>>(&format!("[\"{text}\"]"))
        .ok()
        .filter(|items| items.len() > 1)
        .map(Value::from)
}

/// Common alternative labels, only used when one declared field in the record matches.
fn field_family(name: &str) -> Option<&'static str> {
    const FAMILIES: &[(&str, &[&str])] = &[
        ("action", &["action", "operation", "op"]),
        ("path", &["path", "file_path"]),
        ("paths", &["paths", "file_paths"]),
    ];
    FAMILIES.iter().find_map(|(group, names)| {
        names
            .iter()
            .any(|n| same_spelling(n, name))
            .then_some(*group)
    })
}

/// Rewrite only unknown fields of closed records. Open maps can carry user data, and a
/// second spelling for a supplied field must remain a validation error, not last-write-wins.
fn normalize_keys(schema: &Value, value: &mut Value) {
    if schema["additionalProperties"] != false || schema.get("patternProperties").is_some() {
        return;
    }
    let (Some(fields), Some(object)) = (schema["properties"].as_object(), value.as_object_mut())
    else {
        return;
    };
    let mut renames = std::collections::BTreeMap::new();
    for key in object.keys().filter(|k| !fields.contains_key(*k)) {
        // A JSON-quoted exact key is another candidate, not an earlier rename:
        // account for it in the same collision check as every other spelling.
        let target = if key.trim_start().starts_with('"') {
            serde_json::from_str::<String>(key)
                .ok()
                .and_then(|decoded| fields.get_key_value(&decoded).map(|(k, _)| k.as_str()))
        } else {
            let family = field_family(key);
            unique(fields.keys().map(String::as_str).filter(|f| {
                same_spelling(key, f) || family.is_some_and(|group| field_family(f) == Some(group))
            }))
        };
        if let Some(target) = target
            && !object.contains_key(target)
        {
            renames
                .entry(target)
                .and_modify(|from| *from = None)
                .or_insert_with(|| Some(key.clone()));
        }
    }
    for (to, from) in renames {
        if let Some(v) = from.and_then(|key| object.remove(&key)) {
            object.insert(to.to_owned(), v);
        }
    }
}

/// Use the existing scalar decoder for an explicitly nullable number or boolean.
/// Other unions may accept the original string or admit more than one conversion.
fn scalar_kind(kind: &Value) -> Option<&str> {
    if let Some(single) = kind.as_str() {
        return Some(single);
    }
    let [a, b] = kind.as_array()?.as_slice() else {
        return None;
    };
    let other = if a == "null" {
        b
    } else if b == "null" {
        a
    } else {
        return None;
    };
    other
        .as_str()
        .filter(|k| matches!(*k, "number" | "integer" | "boolean"))
}

/// Never round through floating point: only a literal all-zero fraction is redundant.
fn integer_text(text: &str) -> Option<Value> {
    let text = text.trim();
    let digits = match text.split_once('.') {
        Some((whole, fraction)) if !fraction.is_empty() && fraction.bytes().all(|b| b == b'0') => {
            whole
        }
        Some(_) => return None,
        None => text,
    };
    digits
        .parse::<i64>()
        .ok()
        .map(Value::from)
        .or_else(|| digits.parse::<u64>().ok().map(Value::from))
}

fn normalize_scalars(schema: &Value, value: &mut Value, public_route: bool) {
    // A single complete closed record needs only its array brackets. Never reinterpret a
    // dictionary as a batch or combine this with field pruning or payload coercion.
    if value.is_object() && schema["type"] == "array" && schema["items"]["type"] == "object" {
        let item = &schema["items"];
        if item["additionalProperties"] == false
            && item["required"]
                .as_array()
                .is_some_and(|keys| !keys.is_empty())
            && !["oneOf", "anyOf", "allOf", "$ref", "prefixItems"]
                .iter()
                .any(|key| schema.get(*key).is_some() || item.get(*key).is_some())
            && crate::runtime::arguments::validate(item, value).is_ok()
        {
            *value = Value::Array(vec![value.take()]);
        }
        return;
    }
    if public_route {
        // Decode JSON-encoded containers and bracketless string lists without pruning
        // undeclared fields or rewriting selector spellings.
        if let Some(text) = value.as_str()
            && matches!(schema["type"].as_str(), Some("object" | "array"))
            && let Ok(decoded) = serde_json::from_str::<Value>(text)
            && ((schema["type"] == "object" && decoded.is_object())
                || (schema["type"] == "array" && decoded.is_array()))
        {
            *value = decoded;
        }
        if let Some(items) = string_list(schema, value) {
            *value = items;
        }
    } else {
        normalize_container(schema, value);
    }
    singleton_list(schema, value);
    // A number or boolean where a string is declared is its JSON text (`"from": 3` is "3"),
    // when that text is an allowed value.
    if !public_route
        && scalar_kind(&schema["type"]) == Some("string")
        && (value.is_number() || value.is_boolean())
    {
        let text = value.to_string();
        if schema["enum"]
            .as_array()
            .is_none_or(|choices| choices.iter().any(|choice| choice == text.as_str()))
        {
            *value = Value::from(text);
        }
    }
    if let Some(text) = value.as_str() {
        let converted = match scalar_kind(&schema["type"]) {
            Some("string") if !public_route => schema["enum"]
                .as_array()
                .filter(|choices| !choices.contains(value))
                .and_then(|choices| {
                    unique(
                        choices
                            .iter()
                            .filter_map(Value::as_str)
                            .filter(|choice| same_spelling(text.trim(), choice)),
                    )
                })
                .map(Value::from),
            Some("integer") => integer_text(text),
            Some("number") => serde_json::from_str::<Value>(text.trim())
                .ok()
                .filter(Value::is_number),
            Some("boolean") => match text.trim().to_ascii_lowercase().as_str() {
                "true" => Some(Value::Bool(true)),
                "false" => Some(Value::Bool(false)),
                _ => None,
            },
            _ => None,
        };
        if let Some(converted) = converted {
            *value = converted;
        }
    }
    if let (Some(object), Some(properties)) =
        (value.as_object_mut(), schema["properties"].as_object())
    {
        for (key, child) in object {
            if let Some(sub) = properties.get(key) {
                normalize_scalars(sub, child, public_route);
            }
        }
    } else if let (Some(items), Some(sub)) = (value.as_array_mut(), schema.get("items")) {
        for item in items {
            normalize_scalars(sub, item, public_route);
        }
    }
}

#[cfg(test)]
mod tests;
