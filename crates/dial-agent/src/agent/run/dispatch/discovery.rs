//! `tools` discovery and loading: search the eligible catalog, then change the working set.
//! Neither grants permission; every later call is authorized on its own.
use super::*;

/// Zero-based page size of the eligible-tool listing that `tool_search` serves for query `*`
/// (page 0) and `*:N` (page N). Listing only reports descriptions and status; it enables nothing.
pub(super) const TOOL_LIST_PAGE: usize = 16;
/// Listing descriptions are cut to this many characters so every page stays bounded.
const TOOL_LIST_DESCRIPTION_CHARS: usize = 240;

/// `Ok(None)` for an ordinary capability query. `Ok(Some(page))` for the listing forms `*` and
/// `*:N`. A malformed or non-numeric page is refused rather than searched as a capability query.
fn listing_request(query: &str) -> Result<Option<usize>, String> {
    let query = query.trim();
    if query == "*" {
        return Ok(Some(0));
    }
    let Some(cursor) = query.strip_prefix("*:") else {
        return Ok(None);
    };
    if cursor.is_empty() || !cursor.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(format!(
            "invalid tool listing cursor `{query}`: use `*` for page 0 or `*:N` with a zero-based page number from next_query"
        ));
    }
    cursor
        .parse::<usize>()
        .map(Some)
        .map_err(|_| format!("invalid tool listing cursor `{query}`: page number is out of range"))
}

/// Status and the exact next action for one discovery entry. Discovery never grants permission.
/// `offered_before` says whether the tool was already in the offer before this call changed it:
/// `None` for read-only listings, which cannot tell a tool loaded earlier in this request apart
/// from one the current request already offers.
fn activation_status(loaded: bool, offered_before: Option<bool>) -> (&'static str, &'static str) {
    match (loaded, offered_before) {
        (false, _) => (
            "not_loaded",
            "tools action:load names:[this exact name]; callable next request",
        ),
        (true, Some(true)) => ("already_offered", "call by exact name now"),
        (true, Some(false)) => (
            "loaded_next_request",
            "call by exact name on the next request",
        ),
        (true, None) => (
            "offered",
            "call by exact name; new loads take effect next request",
        ),
    }
}

/// Share identical sibling help only inside one independently readable page or match set.
/// Never replace action-specific arguments, availability, permissions or recovery instructions.
fn share_discovery_help(rows: &mut [Value]) {
    let mut first = std::collections::HashMap::new();
    for row in rows {
        let (Some(tool), Some(description)) = (row["tool"].as_str(), row["description"].as_str())
        else {
            continue;
        };
        if description.len() < 80 {
            continue;
        }
        let name = first
            .entry((tool.to_owned(), description.to_owned()))
            .or_insert_with(|| row["name"].as_str().unwrap_or_default().to_owned());
        if row["name"] != *name {
            let reference = format!("Same description as {name}");
            if reference.len() < description.len() {
                row["description"] = reference.into();
            }
        }
    }
}

/// One zero-based page over the same eligible public entries ranked by discovery.
fn listing_output(
    page: usize,
    entries: &std::collections::BTreeMap<
        String,
        crate::agent::run::tool_exposure::public_discovery::Entry,
    >,
    offered: &[String],
    entry: impl Fn(
        &str,
        &crate::agent::run::tool_exposure::public_discovery::Entry,
        bool,
        Option<bool>,
    ) -> Value,
) -> Result<ToolOutput, String> {
    let total = entries.len();
    if page > 0 && page.saturating_mul(TOOL_LIST_PAGE) >= total {
        return Err(format!(
            "invalid tool listing cursor `*:{page}`: only {} page(s) of eligible tools exist; start from `*`",
            total.div_ceil(TOOL_LIST_PAGE).max(1)
        ));
    }
    let start = page * TOOL_LIST_PAGE;
    let end = (start + TOOL_LIST_PAGE).min(total);
    let mut tools: Vec<Value> = entries
        .iter()
        .skip(start)
        .take(TOOL_LIST_PAGE)
        .map(|(name, item)| entry(name, item, offered.contains(&item.owner), None))
        .collect();
    share_discovery_help(&mut tools);
    let next_query = if end < total {
        json!(format!("*:{}", page + 1))
    } else {
        Value::Null
    };
    Ok(ToolOutput {
        execution: Default::default(),
        data: None,
        text: json!({"listing":true,"page":page,"page_size":TOOL_LIST_PAGE,"total":total,"next_query":next_query,"tools":tools}).to_string(),
        is_error: false,
    })
}
/// Attach advisory prerequisites without changing eligibility, activation or approval.
fn discovery_entry(
    name: &str,
    item: &crate::agent::run::tool_exposure::public_discovery::Entry,
    loaded: bool,
    before: Option<bool>,
    workspace: &std::path::Path,
    config: &Config,
    registry: &crate::tools::integrations::ext::Registry,
) -> Value {
    let (status, default_next) = activation_status(loaded, before);
    let next = if loaded && item.operation.is_some() {
        "use operation arguments; new loads take effect next request".into()
    } else if !loaded && item.shares_owner() {
        format!(
            "tools action:load names:[\"{name}\"]; enables `{}` eligible siblings next request",
            item.owner
        )
    } else {
        default_next.into()
    };
    let description: String = if before.is_some() {
        item.description.clone()
    } else {
        item.description
            .chars()
            .take(TOOL_LIST_DESCRIPTION_CHARS)
            .collect()
    };
    let mut entry = json!({"name":name,"description":description,"status":status,"enabled_next_round":loaded,"next":next});
    item.label(name).add_operation(&mut entry);
    discovery_owner_readiness(&mut entry, &item.owner, workspace, config, registry);
    entry
}

fn discovery_owner_readiness(
    entry: &mut Value,
    name: &str,
    workspace: &std::path::Path,
    config: &Config,
    registry: &crate::tools::integrations::ext::Registry,
) {
    let readiness = json!(crate::tools::surface::catalog::readiness_at(
        name, workspace, config, registry
    ));
    let operations = json!(crate::tools::surface::catalog::operation_readiness(
        name, config
    ));
    entry["readiness"] = readiness;
    entry["operation_readiness"] = operations;
}

impl Agent<'_> {
    pub(super) fn search_tools(&mut self, call: &ToolCall) -> ToolOutput {
        let args = &call.arguments;
        let query = match crate::tools::req_str(args, "query") {
            Ok(query) => query,
            Err(error) => return refused(&error),
        };
        let load = args.get("load").and_then(Value::as_bool) == Some(true);
        let can_load = self.controller_operation_available("tool_load");
        if load && !can_load {
            return refused("tools.load is unavailable under the current mode or tool allowlist");
        }
        // `select:a,b` names exact tools: no ranking, every eligible name is a match.
        let selected: Option<Vec<String>> = query.trim().strip_prefix("select:").map(|names| {
            let mut names: Vec<String> = names
                .split(',')
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .map(str::to_owned)
                .collect();
            let mut seen = std::collections::HashSet::new();
            names.retain(|name| seen.insert(name.clone()));
            names
        });
        if selected
            .as_ref()
            .is_some_and(|names| names.is_empty() || names.len() > 32)
        {
            return refused("`select:` takes 1 to 32 comma-separated exact tool names");
        }
        let listing = match selected {
            Some(_) => None,
            None => match listing_request(query) {
                Ok(listing) => listing,
                Err(error) => return refused(&error),
            },
        };
        // A listing or capability search covers every configured server, so it waits for any still
        // connecting. Exact names that already resolve do not.
        self.ext.adopt_mcp(false);
        let full_help = selected.is_none() && listing.is_none();
        let mut entries = self.public_discovery(full_help);
        let resolved = |name: &str| {
            !self.awaits_mcp(name)
                || entries
                    .iter()
                    .any(|(key, item)| item.label(key).matches(name))
        };
        let settled = listing.is_none()
            && match &selected {
                Some(names) => names.iter().all(|name| resolved(name)),
                None => resolved(query.trim()),
            };
        if !settled {
            self.ext.adopt_mcp(true);
            entries = self.public_discovery(full_help);
        }
        let render = |agent: &Self,
                      name: &str,
                      item: &crate::agent::run::tool_exposure::public_discovery::Entry,
                      loaded,
                      before| {
            let mut entry = discovery_entry(
                name,
                item,
                loaded,
                before,
                agent.workspace.root(),
                agent.config,
                &agent.ext,
            );
            if !loaded && !can_load {
                entry["next"] =
                    "not offered; loading is unavailable under the current mode or tool allowlist"
                        .into();
            } else if !loaded && agent.advertise_direct_calls() {
                entry["next"] = "call now by exact name; no load needed".into();
            }
            entry
        };
        if let Some(page) = listing {
            return listing_output(
                page,
                &entries,
                &self.offered(),
                |name, item, loaded, before| render(self, name, item, loaded, before),
            )
            .unwrap_or_else(|error| refused(&error));
        }
        let candidates: Vec<_> = entries
            .iter()
            .map(|(name, item)| (name.clone(), item.indexed.clone()))
            .collect();
        let priority = |name: &str| self.tool_readiness(&entries[name].owner).routing_priority();
        let mut unknown = Vec::new();
        let mut exact = Vec::new();
        for selector in selected
            .iter()
            .flatten()
            .map(String::as_str)
            .chain(selected.is_none().then_some(query.trim()))
        {
            let matched: Vec<_> = entries
                .iter()
                .filter(|(name, item)| {
                    (selected.is_none()
                        || !matches!(item.owner.as_str(), "tool_search" | "tool_load"))
                        && item.label(name).matches(selector)
                })
                .collect();
            if matched.is_empty() && selected.is_some() {
                unknown.push(selector.to_owned());
            }
            for (name, _) in matched {
                if !exact.iter().any(|(known, _, _)| known == name) {
                    exact.push((name.clone(), String::new(), true));
                }
            }
        }
        if selected.is_none()
            && exact.is_empty()
            && crate::agent::run::public_tools::is_qualified_selector(query.trim())
        {
            return refused(
                "That operation is unavailable under the current mode, registration or tool allowlist; no selection changed",
            );
        }
        let exact_lookup = selected.is_some() || !exact.is_empty();
        let matches = if exact_lookup {
            exact
        } else if search_index::is_conversation_lookup(query) {
            entries
                .iter()
                .filter(|(_, entry)| entry.owner == "session_search")
                .map(|(name, item)| (name.clone(), item.indexed.clone(), true))
                .collect()
        } else {
            crate::agent::model::assistance::discover_with_priority(
                query,
                candidates.clone(),
                &priority,
            )
        };
        if matches.is_empty() && selected.is_none() {
            // A ranking miss is not evidence that the capability is absent. Return the
            // closest partial matches and the same bounded eligible catalog page as `*`,
            // without activating anything.
            let partial =
                crate::agent::model::assistance::partial_matches(query, candidates, &priority);
            let offered = self.offered();
            let mut partial: Vec<Value> = partial
                .into_iter()
                .map(|name| {
                    let item = &entries[&name];
                    render(self, &name, item, offered.contains(&item.owner), None)
                })
                .collect();
            share_discovery_help(&mut partial);
            let reason = if partial.is_empty() {
                "No ranked match; inspect the eligible catalog before concluding a capability is unavailable. Listing grants no permission and loads no tools."
            } else {
                "No tool matched most query terms; `search_matches` are the closest partial matches. Inspect the eligible catalog, use `tools` action=load with the exact match in names, or search again with fewer, specific words. Matches and listing grant no permission and load no tools."
            };
            return match listing_output(0, &entries, &offered, |name, item, loaded, before| {
                render(self, name, item, loaded, before)
            }) {
                Ok(mut output) => {
                    let mut page: Value = serde_json::from_str(&output.text)
                        .expect("listing_output serializes a JSON object");
                    page["search_matches"] = json!(partial);
                    page["fallback_reason"] = json!(reason);
                    output.text = page.to_string();
                    output
                }
                Err(error) => refused(&error),
            };
        }
        let offered_before = self.offered();
        let mut pending: Vec<String> = Vec::new();
        for (name, _, activate) in &matches {
            if *activate {
                let owner = &entries[name].owner;
                if !offered_before.contains(owner) && !pending.contains(owner) {
                    pending.push(owner.clone());
                }
            }
        }
        // A discovery load is atomic: an unavailable selector must not leave an
        // unrelated match activated. Eligible dotted matches resolve to their owners.
        if load && unknown.is_empty() {
            if !pending.is_empty()
                && let Err(error) = self.select_tools(&pending, &[])
            {
                return refused(&error.to_string());
            }
        } else if args.get("load").is_none() && !self.stable_tool_offer() && selected.is_none() {
            // Only older native discovery can omit `load` and retain the working set.
            // Public discovery always supplies an explicit flag before dispatch.
            if let Err(error) = self.activate_tools(&pending) {
                return refused(&format!("persisting discovered tools: {error:#}"));
            }
        }
        let offered = self.offered();
        let mut matches: Vec<Value> = matches
            .into_iter()
            .map(|(name, _, _)| {
                let item = &entries[&name];
                let mut entry = render(
                    self,
                    &name,
                    item,
                    offered.contains(&item.owner),
                    Some(offered_before.contains(&item.owner)),
                );
                entry["parameters"] = item.parameters.clone().into();
                if !load
                    && selected.is_none()
                    && name.eq_ignore_ascii_case(query.trim())
                    && offered_before.contains(&item.owner)
                    && let Some(call) = item.call_hint()
                {
                    entry["call"] = call;
                }
                entry
            })
            .collect();
        share_discovery_help(&mut matches);
        // Record native owners for the internal deferred surface. Provider projection
        // removes references to owners that are replaced by grouped definitions.
        let mut shown: Vec<String> = matches
            .iter()
            .filter_map(|entry| Some(entries.get(entry["name"].as_str()?)?.owner.clone()))
            .collect();
        shown.sort();
        shown.dedup();
        if load
            && unknown.is_empty()
            && matches
                .iter()
                .all(|entry| entry["enabled_next_round"] == true)
            && let Err(error) = self.note_tool_references(&call.id, &shown)
        {
            return refused(&format!("persisting tool references: {error:#}"));
        }
        matches.extend(unknown.into_iter().map(|name| {
            let next = self.unavailable_reason(&name);
            json!({"name":name,"status":"unavailable","enabled_next_round":false,"next":next})
        }));
        ToolOutput {
            execution: Default::default(),
            data: None,
            text: json!(matches).to_string(),
            is_error: false,
        }
    }

    /// Why an exact name did not resolve, and what to do instead.
    fn unavailable_reason(&self, name: &str) -> String {
        if self.ext.contains(name) || crate::agent::run::public_tools::is_builtin_name(name) {
            return "a known tool, but the current mode, registration or tool allowlist excludes it; use another eligible tool".into();
        }
        if name.starts_with("mcp__")
            && let Some(servers) = self.ext.mcp_unavailable()
        {
            return format!(
                "no connected MCP server offers it; unavailable servers: {}. Check `mcp` action=list",
                servers.join(", ")
            );
        }
        "not an eligible tool name; search by capability or list the catalog with `*`".into()
    }

    pub(super) fn load_tools(&mut self, call: &ToolCall) -> ToolOutput {
        let args = &call.arguments;
        let mut requested: Vec<String> = args["names"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect();
        let mut unload: Vec<String> = args["unload"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect();
        if requested
            .iter()
            .chain(&unload)
            .any(|name| self.awaits_mcp(name))
        {
            self.ext.adopt_mcp(true);
        }
        requested = match self.load_owners(&requested) {
            Ok(owners) => owners,
            Err(error) => return refused(&error),
        };
        unload = match self.selection_owners(&unload) {
            Ok(owners) => owners,
            Err(error) => return refused(&error),
        };
        // Fuzzy-resolve unambiguous near-miss tool names (e.g. browser_evaluate -> browser_eval)
        // against the available catalog before failing with "unavailable tool".
        let catalog_names = self.catalog();
        for name in &mut requested {
            if !catalog_names.contains(name) {
                let lower = name.to_ascii_lowercase();
                let candidates: Vec<&String> = catalog_names
                    .iter()
                    .filter(|cat| {
                        let cat_l = cat.to_ascii_lowercase();
                        let shorter = lower.len().min(cat_l.len());
                        shorter >= 6
                            && (lower.starts_with(&cat_l)
                                || cat_l.starts_with(&lower)
                                || lower.ends_with(&cat_l)
                                || cat_l.ends_with(&lower))
                    })
                    .collect();
                if candidates.len() == 1 {
                    *name = candidates[0].clone();
                }
            }
        }
        requested.sort();
        requested.dedup();
        unload.sort();
        unload.dedup();
        let offered_before = self.offered();
        if let Err(error) = self.select_tools(&requested, &unload) {
            if matches!(
                error,
                crate::agent::run::tool_exposure::SelectToolsError::Unavailable
            ) {
                let catalog = self.catalog();
                let missing: Vec<&str> = requested
                    .iter()
                    .chain(&unload)
                    .filter(|name| !catalog.contains(*name))
                    .map(String::as_str)
                    .collect();
                let search_query = missing.join(" ");
                let available = self.public_discovery(false);
                let candidates: Vec<_> = available
                    .iter()
                    .map(|(name, item)| (name.clone(), item.indexed.clone()))
                    .collect();
                let priority = |name: &str| {
                    self.tool_readiness(&available[name].owner)
                        .routing_priority()
                };
                let ranked = crate::agent::model::assistance::discover_with_priority(
                    &search_query,
                    candidates.clone(),
                    &priority,
                );
                let names: Vec<_> = if ranked.is_empty() {
                    crate::agent::model::assistance::partial_matches(
                        &search_query,
                        candidates,
                        &priority,
                    )
                } else {
                    ranked.into_iter().map(|(name, _, _)| name).collect()
                };
                let suggestions: Vec<_> = names
                    .into_iter()
                    .take(5)
                    .map(|name| {
                        let description: String =
                            available[&name].description.chars().take(120).collect();
                        format!("{name}: {description}")
                    })
                    .collect();
                if !suggestions.is_empty() {
                    return refused(&format!(
                        "{error}. Unknown: [{}]. Closest available tools:\n- {}",
                        missing.join(", "),
                        suggestions.join("\n- ")
                    ));
                }
            }
            return refused(&error.to_string());
        }
        let offered = self.offered();
        let mut entries = Vec::new();
        let mut effective = Vec::new();
        let mut deferred = Vec::new();
        let available = self.public_discovery(false);
        for (names, action) in [(&requested, "load"), (&unload, "unload")] {
            for name in names {
                let loaded = offered.contains(name);
                let (status, next) = activation_status(loaded, Some(offered_before.contains(name)));
                let eligible = self.tool_eligible(name);
                let next = if eligible {
                    next
                } else {
                    "unavailable under the current mode or tool allowlist; loading cannot bypass this boundary"
                };
                if !eligible {
                    // An explicit unload can clear a stale backend pin without making
                    // any of its currently withheld operations appear in discovery.
                    entries.push(json!({"name": name, "action": action, "eligible": false,
                        "status": status, "enabled_next_round": loaded,
                        "retained_by_policy": false, "next": next}));
                    deferred.push(name.as_str());
                    continue;
                }
                for (label, item) in available.iter().filter(|(_, item)| &item.owner == name) {
                    let mut entry = json!({
                        "name": label,
                        "action": action,
                        "eligible": eligible,
                        "status": status,
                        "enabled_next_round": loaded,
                        "retained_by_policy": action == "unload" && loaded,
                        "next": next,
                    });
                    item.label(label).add_operation(&mut entry);
                    discovery_owner_readiness(
                        &mut entry,
                        name,
                        self.workspace.root(),
                        self.config,
                        &self.ext,
                    );
                    entries.push(entry);
                    if loaded {
                        effective.push(label.as_str());
                    } else {
                        deferred.push(label.as_str());
                    }
                }
            }
        }
        // A load that made every requested tool callable can be shown as the loaded
        // definitions on a route that defers tools; any unload keeps the text.
        if unload.is_empty()
            && deferred.is_empty()
            && let Err(error) = self.note_tool_references(&call.id, &requested)
        {
            return refused(&format!("persisting tool references: {error:#}"));
        }
        let mut readiness_notes: Vec<String> = Vec::new();
        let mut call_hints: Vec<String> = Vec::new();
        for entry in &entries {
            let label = entry["name"].as_str().unwrap_or_default();
            if entry["enabled_next_round"] == true
                && let Some(tool) = entry["tool"].as_str()
                && let Some(op) = entry.pointer("/operation/action").and_then(Value::as_str)
            {
                let hint = format!("{tool} action={op}");
                if call_hints.len() < 8 && !call_hints.contains(&hint) {
                    call_hints.push(hint);
                }
            }
            if let Some(state) = entry.pointer("/readiness/state").and_then(Value::as_str)
                && matches!(state, "missing_prerequisite" | "unsupported")
            {
                let reason = entry
                    .pointer("/readiness/reason")
                    .and_then(Value::as_str)
                    .unwrap_or(state);
                let note = format!("{label}: {reason}");
                if !readiness_notes.contains(&note) {
                    readiness_notes.push(note);
                }
            }
        }
        let mut summary = format!(
            "Selection persisted. Next request: offered [{}]; not offered [{}]. Unload removes explicit activation, but policy retains core tools. Loading grants no permission and does not enable calls in this batch.",
            effective.join(", "),
            deferred.join(", ")
        );
        if !call_hints.is_empty() {
            summary.push_str(&format!("\nCall shapes: {}.", call_hints.join(", ")));
        }
        if !readiness_notes.is_empty() {
            summary.push_str(&format!(
                "\nReadiness notes: {}.",
                readiness_notes.join("; ")
            ));
        }
        ToolOutput {
            execution: Default::default(),
            data: Some(json!({"selection_persisted": true, "tools": entries})),
            text: summary,
            is_error: false,
        }
    }
}
