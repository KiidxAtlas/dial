//! Explicit search strategies. Never infer outbound terms from arbitrary workspace text.
use super::{MAX_QUERY_CHARS, SearchReply, project::Dependency, search_providers::dedup_key};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Intent {
    Quick,
    Docs,
    Code,
    Debug,
    Research,
    Recent,
    Similar,
}

/// Exa deprecated URL similarity in favor of descriptive search. The seed is only
/// for local exclusion: never fetch it or submit it to the provider.
pub(super) fn similar_source(query: &str) -> Result<(&str, &str), String> {
    let (source, description) = query.split_once('\n').unwrap_or((query, ""));
    let source = source.trim().split(['?', '#']).next().unwrap_or_default();
    let invalid = "similar requires a public HTTP(S) source URL without credentials";
    super::fetch::parse_url(source).map_err(|_| invalid)?;
    let url = url::Url::parse(source).map_err(|_| invalid)?;
    let domain = url.domain().ok_or(invalid)?.trim_end_matches('.');
    if !domain.contains('.')
        || matches!(
            domain.rsplit('.').next(),
            Some(
                "localhost" | "local" | "internal" | "lan" | "onion" | "test" | "invalid" | "arpa"
            )
        )
    {
        return Err(invalid.into());
    }
    let description = description.trim();
    if description.is_empty() || description.contains("://") {
        return Err("put a public page title or description without URLs on the line after the source URL; Dial does not fetch the source".into());
    }
    Ok((source, description))
}

pub(super) fn exclude_source(reply: &mut SearchReply, source: &str) {
    let key = dedup_key(source);
    reply
        .results
        .retain(|r| dedup_key(r.url.split('?').next().unwrap_or_default()) != key);
}

pub(super) fn expand(
    query: &str,
    intent: Option<Intent>,
    dependency: Option<(&str, &Dependency)>,
) -> Result<String, String> {
    let mut text = query.to_owned();
    if let Some((package, dep)) = dependency {
        text.push_str(&format!(" {} {package} {}", dep.ecosystem, dep.version));
    }
    text.push_str(match intent {
        Some(Intent::Docs) => " official API documentation",
        Some(Intent::Code) => " open source implementation examples GitHub",
        Some(Intent::Debug) => " upstream issue regression fix migration",
        Some(Intent::Similar) => " similar projects alternatives implementations",
        _ => "",
    });
    let extra = if intent == Some(Intent::Research) {
        RESEARCH.iter().map(|(_, s)| s.len()).max().unwrap_or(0)
    } else {
        0
    };
    if text.chars().count() + extra > MAX_QUERY_CHARS {
        return Err(format!(
            "expanded search exceeds {MAX_QUERY_CHARS} characters; shorten query"
        ));
    }
    Ok(text)
}

pub(super) const RESEARCH: [(&str, &str); 3] = [
    ("primary", " official specifications documentation"),
    ("implementations", " real world implementation examples"),
    (
        "counterevidence",
        " limitations issues independent benchmarks",
    ),
];

pub(super) fn rank(
    reply: &mut SearchReply,
    intent: Option<Intent>,
    dependency: Option<(&str, &Dependency)>,
) {
    if intent.is_none() && dependency.is_none() {
        return;
    }
    let mut seen = std::collections::HashSet::new();
    reply.results.retain(|r| seen.insert(dedup_key(&r.url)));
    reply.results.sort_by_key(|result| {
        let Ok(url) = url::Url::parse(&result.url) else {
            return (true, true);
        };
        let host = url.host_str().unwrap_or_default();
        let path = url.path();
        let repo = matches!(host, "github.com" | "gitlab.com" | "codeberg.org");
        let preferred = match intent {
            Some(Intent::Docs) => {
                host.starts_with("docs.")
                    || host == "developer.mozilla.org"
                    || path.contains("/docs/")
            }
            Some(Intent::Debug) => {
                repo && ["/issues/", "/pull/", "/releases/"]
                    .iter()
                    .any(|s| path.contains(s))
            }
            Some(Intent::Code) => repo && !path.contains("/issues/"),
            _ => false,
        };
        let exact = dependency.is_some_and(|(name, dep)| {
            path.contains(name)
                && path
                    .split('/')
                    .any(|part| part.trim_start_matches('v') == dep.version)
        });
        (!exact, !preferred)
    });
    if let Some((name, dep)) = dependency {
        let prefix = format!("/{name}/");
        for result in &mut reply.results {
            if let Ok(url) = url::Url::parse(&result.url)
                && url.host_str() == Some("docs.rs")
                && let Some(version) = url
                    .path()
                    .strip_prefix(&prefix)
                    .and_then(|tail| tail.split('/').next())
                && version != dep.version
                && (version == "latest" || version.starts_with(|c: char| c.is_ascii_digit()))
            {
                result.snippet = format!(
                    "[docs.rs {version}; lockfile {} — check compatibility] {}",
                    dep.version, result.snippet
                );
            }
        }
    }
}

#[cfg(test)]
mod tests;
