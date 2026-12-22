use super::*;

#[test]
fn route_urls_follow_protocol_conventions() {
    assert_eq!(
        route_url(
            ApiProtocol::ChatCompletions,
            "https://api.githubcopilot.com",
            false
        )
        .unwrap(),
        "https://api.githubcopilot.com/v1/chat/completions"
    );
    assert_eq!(
        route_url(ApiProtocol::Responses, "https://x.example/v1", false).unwrap(),
        "https://x.example/v1/responses"
    );
    assert_eq!(
        route_url(ApiProtocol::Anthropic, "https://x.example/v1", false).unwrap(),
        "https://x.example/v1/messages"
    );
    assert_eq!(
        route_url(
            ApiProtocol::Copilot,
            "https://api.githubcopilot.com/",
            false
        )
        .unwrap(),
        "https://api.githubcopilot.com"
    );
    assert!(route_url(ApiProtocol::Copilot, "http://remote.example", false).is_err());
}
