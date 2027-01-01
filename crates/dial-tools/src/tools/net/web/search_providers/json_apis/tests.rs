use super::*;

fn query(recency: Option<Recency>) -> Query<'static> {
    Query {
        text: "rust & async",
        limit: 3,
        recency,
        filter: &super::super::domains::UNFILTERED,
        today: 19_723, // 2024-01-01
        intent: None,
    }
}

fn body(request: &HttpRequest) -> Value {
    serde_json::from_str(request.body.as_deref().expect("POST body")).unwrap()
}

fn header<'a>(request: &'a HttpRequest, name: &str) -> Option<&'a str> {
    request
        .headers
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, v)| v.as_str())
}

#[test]
fn brave_builds_a_get_with_token_header_and_freshness() {
    let request = brave(&query(Some(Recency::Week)), "tok");
    assert_eq!(request.method(), "GET");
    assert!(request.url.starts_with(BRAVE_URL));
    assert!(request.url.contains("q=rust%20%26%20async"));
    assert!(request.url.contains("count=3"));
    assert!(request.url.ends_with("&freshness=pw"));
    assert_eq!(header(&request, "X-Subscription-Token"), Some("tok"));
    assert_eq!(header(&request, "Authorization"), None);
}

#[test]
fn brave_parses_web_results_stripping_markup() {
    let value = json!({"web": {"results": [{
        "title": "<strong>Rust</strong> &amp; co",
        "url": "https://rust-lang.org/",
        "description": "A <strong>fast</strong> language.",
        "extra_snippets": ["More detail"]
    }, {"title": "bad", "url": "ftp://x"}]}});
    let parsed = parse_brave(&value).unwrap();
    assert_eq!(parsed.answer, None);
    assert_eq!(parsed.results.len(), 1);
    assert_eq!(parsed.results[0].title, "Rust & co");
    assert_eq!(parsed.results[0].snippet, "A fast language. More detail");
    assert!(parse_brave(&json!({})).unwrap().results.is_empty());
}

#[test]
fn tavily_posts_json_with_bearer_and_time_range() {
    let request = tavily(&query(Some(Recency::Month)), "tk");
    assert_eq!(request.method(), "POST");
    assert_eq!(request.url, TAVILY_URL);
    assert_eq!(header(&request, "Authorization"), Some("Bearer tk"));
    let sent = body(&request);
    assert_eq!(sent["query"], "rust & async");
    assert_eq!(sent["max_results"], 3);
    assert_eq!(sent["time_range"], "month");
    assert_eq!(sent["search_depth"], "basic");
}

#[test]
fn tavily_parses_results_and_answer() {
    let value = json!({
        "answer": "Rust is fast.",
        "results": [{"title": "T", "url": "https://a.example/", "content": "body"}]
    });
    let parsed = parse_tavily(&value).unwrap();
    assert_eq!(parsed.answer.as_deref(), Some("Rust is fast."));
    assert_eq!(parsed.results[0].snippet, "body");
    assert!(parse_tavily(&json!({})).is_err());
}

#[test]
fn exa_posts_camel_case_body_and_dates_the_window() {
    let request = exa(&query(Some(Recency::Day)), "ek");
    assert_eq!(request.url, EXA_URL);
    assert_eq!(header(&request, "x-api-key"), Some("ek"));
    let sent = body(&request);
    assert_eq!(sent["numResults"], 3);
    assert_eq!(sent["contents"]["summary"]["query"], "rust & async");
    assert_eq!(sent["startPublishedDate"], "2023-12-31T00:00:00.000Z");
}

#[test]
fn exa_quick_requests_passages_and_dates_them() {
    let mut q = query(None);
    q.intent = Some(super::super::super::strategy::Intent::Quick);
    let sent = body(&exa(&q, "test"));
    assert_eq!(sent["type"], "lite");
    assert_eq!(sent["contents"], json!({"highlights":true}));
    let parsed = parse_exa(&json!({"results":[{"url":"https://example.org", "highlights":["passage"], "publishedDate":"2026-01-02T00:00:00Z"}]})).unwrap();
    assert_eq!(parsed.results[0].snippet, "[2026-01-02] passage");
}

#[test]
fn exa_parses_results_and_synthesizes_answer_from_summaries() {
    let value = json!({"results": [
        {"title": "One", "url": "https://1.example/", "summary": "First summary"},
        {"title": "Two", "url": "https://2.example/", "text": "plain text"},
        {"url": "https://3.example/", "highlights": ["h1", "h2"]}
    ]});
    let parsed = parse_exa(&value).unwrap();
    assert_eq!(parsed.results.len(), 3);
    assert_eq!(parsed.results[1].snippet, "plain text");
    assert_eq!(parsed.results[2].title, "https://3.example/");
    assert_eq!(parsed.results[2].snippet, "h1 h2");
    assert_eq!(parsed.answer.as_deref(), Some("**One**: First summary"));
}

#[test]
fn serper_posts_api_key_header_and_reads_answer_box() {
    let request = serper(&query(Some(Recency::Year)), "sk");
    assert_eq!(request.url, SERPER_URL);
    assert_eq!(header(&request, "X-API-KEY"), Some("sk"));
    assert_eq!(body(&request)["tbs"], "qdr:y");

    let value = json!({
        "answerBox": {"snippet": "Quick fact"},
        "organic": [{"title": "Org", "link": "https://o.example/", "snippet": "s"}]
    });
    let parsed = parse_serper(&value).unwrap();
    assert_eq!(parsed.answer.as_deref(), Some("Quick fact"));
    assert_eq!(parsed.results[0].url, "https://o.example/");
}

#[test]
fn kagi_posts_bearer_body_with_after_filter() {
    let request = kagi(&query(Some(Recency::Week)), "kk");
    assert_eq!(request.url, KAGI_URL);
    assert_eq!(header(&request, "Authorization"), Some("Bearer kk"));
    let sent = body(&request);
    assert_eq!(sent["workflow"], "search");
    assert_eq!(sent["filters"]["after"], "2023-12-25");
}

#[test]
fn kagi_parses_search_news_and_direct_answer() {
    let value = json!({
        "data": {
            "search": [{"url": "https://s.example/", "title": "S", "snippet": "sn"}],
            "news": [{"url": "https://n.example/", "title": "N"}],
            "direct_answer": [{"snippet": "42"}]
        }
    });
    let parsed = parse_kagi(&value).unwrap();
    assert_eq!(parsed.answer.as_deref(), Some("42"));
    assert_eq!(parsed.results[0].title, "S");
    assert_eq!(parsed.results[1].title, "[News] N");
    assert_eq!(parsed.results[1].url, "https://n.example/");
}

#[test]
fn jina_gets_encoded_path_with_headers() {
    let request = jina(&query(None), "jk");
    assert_eq!(request.url, "https://s.jina.ai/rust%20%26%20async?count=3");
    assert_eq!(header(&request, "Authorization"), Some("Bearer jk"));
    assert_eq!(header(&request, "X-Respond-With"), Some("no-content"));
}

#[test]
fn jina_parses_bare_array_and_envelope() {
    let bare = json!([{"title": "A", "url": "https://a.example/", "description": "d"}]);
    assert_eq!(parse_jina(&bare).unwrap().results[0].snippet, "d");
    let enveloped =
        json!({"code": 200, "data": [{"title": "B", "url": "https://b.example/", "content": "c"}]});
    assert_eq!(parse_jina(&enveloped).unwrap().results[0].snippet, "c");
    assert!(parse_jina(&json!({"code": 500})).is_err());
}

#[test]
fn bing_uses_subscription_header_and_year_date_range() {
    let request = bing(&query(Some(Recency::Year)), "bk", BING_URL);
    assert!(request.url.starts_with(BING_URL));
    assert!(request.url.contains("count=3"));
    assert!(request.url.ends_with("&freshness=2023-01-01..2024-01-01"));
    assert_eq!(header(&request, "Ocp-Apim-Subscription-Key"), Some("bk"));
    assert!(
        bing(&query(Some(Recency::Day)), "bk", BING_URL)
            .url
            .ends_with("&freshness=Day")
    );
}

#[test]
fn bing_parses_web_pages_value() {
    let value = json!({"webPages": {"value": [
        {"name": "N", "url": "https://n.example/", "snippet": "s"}
    ]}});
    let parsed = parse_bing(&value).unwrap();
    assert_eq!(parsed.results[0].title, "N");
    assert!(parse_bing(&json!({})).unwrap().results.is_empty());
}

#[test]
fn google_cse_puts_key_and_cx_in_the_query_and_caps_num_at_ten() {
    let request = google(&query(Some(Recency::Month)), "gk", "cx1");
    assert_eq!(request.method(), "GET");
    assert!(request.url.starts_with(GOOGLE_URL));
    assert!(
        request
            .url
            .contains("key=gk&cx=cx1&q=rust%20%26%20async&num=3")
    );
    assert!(request.url.ends_with("&dateRestrict=m1"));
    assert!(request.headers.is_empty());
    let wide = google(
        &Query {
            limit: 20,
            ..query(None)
        },
        "gk",
        "cx1",
    );
    assert!(wide.url.contains("num=10"));
}

#[test]
fn google_parses_items() {
    let value = json!({"items": [{"title": "G", "link": "https://g.example/", "snippet": "s"}]});
    let parsed = parse_google(&value).unwrap();
    assert_eq!(parsed.results[0].url, "https://g.example/");
    assert!(parse_google(&json!({})).unwrap().results.is_empty());
}

#[test]
fn firecrawl_builds_a_bearer_post_with_tbs() {
    let request = firecrawl(&query(Some(Recency::Month)), "fk");
    assert_eq!(request.method(), "POST");
    assert_eq!(request.url, FIRECRAWL_URL);
    assert_eq!(header(&request, "Authorization"), Some("Bearer fk"));
    let sent = body(&request);
    assert_eq!(sent["query"], "rust & async");
    assert_eq!(sent["limit"], 3);
    assert_eq!(sent["tbs"], "qdr:m");
    assert!(body(&firecrawl(&query(None), "fk")).get("tbs").is_none());
}

#[test]
fn firecrawl_parses_v2_and_v1_shapes_and_failures() {
    let v2 = json!({"success": true, "data": {"web": [
        {"title": "Rust", "url": "https://rust-lang.org/", "description": "A language."},
        {"title": "bad", "url": "javascript:x"}
    ]}});
    let parsed = parse_firecrawl(&v2).unwrap();
    assert_eq!(parsed.results.len(), 1);
    assert_eq!(parsed.results[0].snippet, "A language.");
    let v1 = json!({"success": true, "data": [{"url": "https://a.example/", "description": "d"}]});
    let parsed = parse_firecrawl(&v1).unwrap();
    assert_eq!(parsed.results[0].title, "https://a.example/");
    let failed = parse_firecrawl(&json!({"success": false, "error": "quota"})).unwrap_err();
    assert!(failed.contains("quota"), "{failed}");
    assert!(parse_firecrawl(&json!({"success": true})).is_err());
}

#[test]
fn parallel_builds_an_api_key_post_with_objective_and_excerpts() {
    let request = parallel(&query(Some(Recency::Week)), "pk");
    assert_eq!(request.url, PARALLEL_URL);
    assert_eq!(header(&request, "x-api-key"), Some("pk"));
    assert!(header(&request, "parallel-beta").is_some());
    assert_eq!(header(&request, "Authorization"), None);
    let sent = body(&request);
    assert_eq!(sent["search_queries"][0], "rust & async");
    assert!(sent["objective"].as_str().unwrap().contains("past week"));
    assert_eq!(sent["max_results"], 3);
    assert!(body(&parallel(&query(None), "pk"))["objective"] == "rust & async");
}

#[test]
fn parallel_parses_excerpts_into_snippets() {
    let value = json!({"search_id": "s", "results": [
        {"url": "https://a.example/", "title": "A", "excerpts": ["one", " two "]},
        {"url": "ftp://b.example/", "title": "B"}
    ]});
    let parsed = parse_parallel(&value).unwrap();
    assert_eq!(parsed.results.len(), 1);
    assert_eq!(parsed.results[0].snippet, "one two");
    assert!(parse_parallel(&json!({})).is_err());
}

#[test]
fn zai_builds_a_bearer_post_with_recency_bucket() {
    let request = zai(&query(Some(Recency::Day)), "zk");
    assert_eq!(request.url, ZAI_URL);
    assert_eq!(header(&request, "Authorization"), Some("Bearer zk"));
    let sent = body(&request);
    assert_eq!(sent["search_engine"], "search-prime");
    assert_eq!(sent["search_query"], "rust & async");
    assert_eq!(sent["count"], 3);
    assert_eq!(sent["search_recency_filter"], "oneDay");
    assert!(
        body(&zai(&query(None), "zk"))
            .get("search_recency_filter")
            .is_none()
    );
}

#[test]
fn zai_parses_search_results_and_api_errors() {
    let value = json!({"search_result": [
        {"title": "Rust", "link": "https://rust-lang.org/", "content": "Fast.", "media": "x"},
        {"title": "no link"}
    ]});
    let parsed = parse_zai(&value).unwrap();
    assert_eq!(parsed.results.len(), 1);
    assert_eq!(parsed.results[0].snippet, "Fast.");
    let error = parse_zai(&json!({"error": {"message": "bad key"}})).unwrap_err();
    assert!(error.contains("bad key"), "{error}");
    assert!(parse_zai(&json!({})).is_err());
}
