use super::super::search::SearchResult;
use super::*;

#[test]
fn locked_docs_prefer_exact_release_and_flag_other_versions() {
    let dep = Dependency {
        version: "0.7.9".into(),
        ecosystem: "cargo",
    };
    let context = Some(("axum", &dep));
    assert_eq!(
        expand("serve", Some(Intent::Docs), context).unwrap(),
        "serve cargo axum 0.7.9 official API documentation"
    );
    let results = ["0.7.90", "latest", "0.7.9", "0.7.9/#dup"]
        .map(|v| SearchResult {
            title: v.into(),
            url: format!("https://docs.rs/axum/{v}"),
            snippet: String::new(),
        })
        .to_vec();
    let mut reply = SearchReply {
        origins: Default::default(),
        via: Some("exa"),
        cached: false,
        results,
        answer: None,
        note: None,
    };
    rank(&mut reply, Some(Intent::Docs), context);
    assert_eq!(reply.results.len(), 3);
    assert_eq!(reply.results[0].title, "0.7.9");
    assert!(reply.results[0].snippet.is_empty());
    assert!(
        reply.results[1..]
            .iter()
            .all(|r| r.snippet.contains("check compatibility"))
    );
}

#[test]
fn exa_similarity_uses_only_the_description_and_excludes_the_seed() {
    use super::super::SearchArgs;
    use serde_json::json;

    let mut args = json!({
        "intent":"similar", "provider":"exa",
        "query":"https://www.example.com/item?token=private#fragment\nOpaque page title"
    });
    let input = SearchArgs::parse(&args).unwrap();
    assert_eq!(input.query, "Opaque page title");
    let source = input.similar_source.unwrap();
    assert_eq!(source, "https://www.example.com/item");
    let mut reply = SearchReply {
        origins: Default::default(),
        via: Some("exa"),
        cached: false,
        results: [
            "http://example.com/item/?utm=x",
            "https://example.com/item2",
        ]
        .map(|url| SearchResult {
            title: String::new(),
            url: url.into(),
            snippet: String::new(),
        })
        .to_vec(),
        answer: None,
        note: None,
    };
    exclude_source(&mut reply, source);
    assert_eq!(reply.results.len(), 1);
    assert_eq!(reply.results[0].url, "https://example.com/item2");

    for extra in [
        json!({"provider":"auto"}),
        json!({"provider":"brave"}),
        json!({"package":"axum"}),
        json!({"per_domain":true, "domains":["example.com"]}),
    ] {
        let mut request = args.clone();
        request
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        assert!(SearchArgs::parse(&request).is_err(), "{extra}");
    }
    for query in [
        "https://example.com/id",
        "https://user@example.com/\ntitle",
        "https://intranet/\ntitle",
        "https://app.internal/\ntitle",
        "https://127.1/\ntitle",
        "https://[::1]/\ntitle",
        "file:///tmp/a\ntitle",
        "https://example.com/\ntitle https://example.com/?secret",
    ] {
        args["query"] = json!(query);
        assert!(SearchArgs::parse(&args).is_err(), "{query}");
    }
    args["query"] = json!("ordinary terms");
    assert!(SearchArgs::parse(&args).unwrap().similar_source.is_none());
}
