//! Web tool setting declarations (`web_fetch`, `web_search`). The `web` table keeps its structured
//! editor under Tools → Configuration for the reader chain and search endpoint.
use super::*;

/// Every backend `web_search` accepts, dedicated services first. A `dial-tools` test keeps this list
/// equal to the tool's own.
const SEARCH_PROVIDERS: EnumValues = &[
    ("auto", "Automatic"),
    ("exa", "Exa"),
    ("brave", "Brave Search"),
    ("tavily", "Tavily"),
    ("perplexity", "Perplexity"),
    ("kagi", "Kagi"),
    ("jina", "Jina"),
    ("serper", "Serper"),
    ("firecrawl", "Firecrawl"),
    ("parallel", "Parallel"),
    ("tinyfish", "TinyFish"),
    ("zai", "Z.AI"),
    ("xai", "xAI"),
    ("deepseek", "DeepSeek"),
    ("kimi", "Kimi"),
    ("synthetic", "Synthetic"),
    ("ollama", "Ollama Cloud"),
    ("bing", "Bing"),
    ("google", "Google Custom Search"),
    ("searxng", "SearXNG (your server)"),
    ("duckduckgo", "DuckDuckGo (no key)"),
    ("startpage", "Startpage (no key)"),
    ("mojeek", "Mojeek (no key)"),
    ("ecosia", "Ecosia (no key)"),
    ("public", "All no-key engines together"),
    ("openai", "OpenAI answers"),
    ("anthropic", "Anthropic answers"),
    ("gemini", "Gemini answers"),
    ("openrouter", "OpenRouter answers"),
    ("codex", "ChatGPT subscription answers"),
];

pub(super) static DECLARATIONS: &[SettingDef] = &[
    field!(
        web.timeout_secs,
        TO,
        "Web",
        "Request timeout",
        "Seconds one web_search request or `read` fetch=true page fetch may take in total, redirects included. Raise it for slow documentation hosts; reading a URL through `read` without fetch keeps the 30-second default.",
        numeric!(Int, 1..=600, step = 5),
    ),
    field!(
        web.search_provider,
        TO,
        "Web",
        "Search provider",
        "Automatic tries every service you added a key for, then free engines that need no key. Choose one to use only that service. Add keys in Dial Desktop under Settings > Web search, with `dial auth key set`, or as environment variables. Ignored when a search URL is set.",
        Kind::Choice(SEARCH_PROVIDERS),
    ),
    field!(
        web.jina_reader,
        TO,
        "Web",
        "Allow Jina reader",
        "Allow the `jina` page reader, which sends each fetched URL to r.jina.ai. Off keeps page URLs on this machine and the target host.",
        Kind::Bool,
    ),
];
