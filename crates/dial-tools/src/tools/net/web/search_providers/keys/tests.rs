use super::super::{AUTO_ORDER, names};
use super::*;
use crate::config::schema::{Kind, registry};

#[test]
fn a_saved_key_configures_its_service_and_the_environment_wins() {
    let home = tempfile::tempdir().unwrap();
    let none = |_: &str| None;
    let blank = |_: &str| Some(" ".to_owned());
    let set = |_: &str| Some("from-env".to_owned());
    for key in &SEARCH_KEYS {
        let variable = key.variable();
        let saved = |name: &str| lookup(home.path(), &none, name);
        assert_eq!(saved(variable), None, "{variable}");
        let refusal = chain(key.name(), &saved).unwrap_err();
        assert!(refusal.contains("dial auth key set") && refusal.contains(variable));

        catalog::save_credential(home.path(), &key.endpoint().base_url, key.name()).unwrap();
        assert_eq!(saved(variable).as_deref(), Some(key.name()));
        assert_eq!(chain(key.name(), &saved).unwrap(), [key.provider]);
        assert!(chain("auto", &saved).unwrap().contains(&key.provider));
        // A blank variable is not a key; a set one overrides the saved key.
        assert_eq!(
            lookup(home.path(), &blank, variable).as_deref(),
            Some(key.name())
        );
        assert_eq!(
            lookup(home.path(), &set, variable).as_deref(),
            Some("from-env")
        );
    }
    assert_eq!(lookup(Path::new(""), &none, "EXA_API_KEY"), None);
}

#[test]
fn shared_search_auth_is_explicit_and_exa_only() {
    let trial = tempfile::tempdir().unwrap();
    let shared = tempfile::tempdir().unwrap();
    for key in SEARCH_KEYS {
        catalog::save_credential(shared.path(), &key.endpoint().base_url, key.name()).unwrap();
        let name = key.variable();
        let get = |enabled, env: Env| {
            search_lookup(trial.path(), env, name, enabled, || {
                Some(shared.path().into())
            })
        };
        assert_eq!(get(false, &|_| None), None);
        assert_eq!(
            get(true, &|_| None).as_deref(),
            (name == "EXA_API_KEY").then_some("exa")
        );
        assert_eq!(
            get(true, &|_| Some("override".into())).as_deref(),
            Some("override")
        );
        assert_eq!(lookup(trial.path(), &|_| None, name), None);
    }
}

#[test]
fn a_provider_dial_cannot_save_a_key_for_only_names_its_variable() {
    let refusal = chain("xai", &|_| None).unwrap_err();
    assert!(refusal.contains("XAI_API_KEY") && !refusal.contains("dial auth key set"));
}

#[test]
fn a_model_providers_saved_key_never_pays_for_automatic_searches() {
    let home = tempfile::tempdir().unwrap();
    let before = chain("auto", &|name| lookup(home.path(), &|_| None, name)).unwrap();
    for provider in catalog::key_providers() {
        catalog::save_credential(home.path(), &provider.base_url, "chat-key").unwrap();
    }
    let after = chain("auto", &|name| lookup(home.path(), &|_| None, name)).unwrap();
    assert_eq!(before, after);
}

#[test]
fn the_inventory_follows_the_automatic_order() {
    let listed: Vec<_> = SEARCH_KEYS.iter().map(|key| key.provider).collect();
    let ordered: Vec<_> = AUTO_ORDER
        .into_iter()
        .filter(|provider| listed.contains(provider))
        .collect();
    assert_eq!(listed, ordered);
    for key in &SEARCH_KEYS {
        assert_eq!(key.provider.required_env().len(), 1, "{}", key.name());
    }
}

#[test]
fn the_setting_offers_exactly_the_providers_the_tool_accepts() {
    let def = registry()
        .iter()
        .find(|def| def.path == "web.search_provider")
        .unwrap();
    let Kind::Choice(options) = def.kind else {
        panic!("the search provider offers choices");
    };
    let mut offered: Vec<_> = options.iter().map(|(value, _)| *value).collect();
    let mut accepted = names();
    assert_eq!(offered[0], "auto");
    offered.sort_unstable();
    accepted.sort_unstable();
    assert_eq!(offered, accepted);
}
