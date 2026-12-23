use super::*;

#[test]
fn an_explicit_tier_beats_fast_mode_which_beats_slow_mode() {
    let unset = Config::default().service_tier;
    // (fast mode, slow mode, configured tier, effective tier)
    for (fast, slow, tier, expected) in [
        (false, false, unset.as_str(), "none"),
        (false, true, unset.as_str(), "flex"),
        (true, true, unset.as_str(), "priority"),
        (true, false, unset.as_str(), "priority"),
        (true, true, "ultrafast", "ultrafast"),
    ] {
        let config = Config {
            fast_mode: fast,
            slow_mode: slow,
            service_tier: tier.into(),
            ..Default::default()
        };
        assert_eq!(
            config.effective_service_tier(),
            expected,
            "fast={fast} slow={slow} tier={tier:?}"
        );
    }
}
