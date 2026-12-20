use super::*;

#[test]
fn existing_replay_settings_do_not_enable_microphone_capture() {
    let config: ReplayConfig = toml::from_str("enabled = true\naudio = true").unwrap();
    assert!(config.enabled);
    assert!(config.audio);
    assert!(!config.microphone);
}

#[test]
fn desktop_only_limits_recording_without_enabling_it() {
    let mut config: ReplayConfig = toml::from_str("enabled = true").unwrap();
    assert!(config.enabled_for(false));
    assert!(config.enabled_for(true));
    config.desktop_only = true;
    assert!(!config.enabled_for(false));
    assert!(config.enabled_for(true));
    config.enabled = false;
    assert!(!config.enabled_for(true));
    assert!(!config.enabled_for(false));
}

#[test]
fn microphone_opt_in_round_trips_without_system_audio() {
    let config: ReplayConfig = toml::from_str("enabled = true\nmicrophone = true").unwrap();
    assert!(config.microphone);
    assert!(!config.audio);
    let saved = toml::to_string(&config).unwrap();
    assert_eq!(toml::from_str::<ReplayConfig>(&saved).unwrap(), config);
}

#[test]
fn older_replay_settings_get_the_default_frame_rate() {
    let config: ReplayConfig = toml::from_str("enabled = true\nseconds = 60").unwrap();
    assert_eq!(config.fps, 4);
}
