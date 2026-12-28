use super::*;

#[test]
fn each_missing_setup_step_offers_its_fix() {
    let no_model = dial::config::types::Config::default()
        .require_model()
        .unwrap_err()
        .to_string();
    let no_key = MissingCredential {
        base_url: "https://api.example.com/v1".into(),
    }
    .to_string();
    let sign_in = "request failed: not signed in to Kimi Code; sign in from /providers or run `dial login kimi-code`";
    for (error, fix) in [
        (no_model.as_str(), Fix::Run(Vec::new())),
        (
            no_key.as_str(),
            Fix::SaveKey("https://api.example.com/v1".into()),
        ),
        (sign_in, Fix::Run(vec!["login".into(), "kimi-code".into()])),
    ] {
        assert_eq!(offer_for(error).expect(error).1, fix, "{error}");
    }
}

#[test]
fn other_failures_offer_nothing() {
    for error in [
        "the provider returned status 500",
        "not signed in to Nowhere; run `dial login nowhere`",
        "run `dial login kimi-code`",
    ] {
        assert_eq!(offer_for(error), None, "{error}");
    }
}
