use super::*;

#[test]
fn telemetry_flush_is_bounded() {
    for value in [0, 1, 86400, 86401, u64::MAX] {
        let mut config = Config::default();
        config.telemetry.flush_interval_secs = value;
        assert_eq!(
            config.validate().is_ok(),
            (1..=86400).contains(&value),
            "telemetry: {value}"
        );
    }
}
