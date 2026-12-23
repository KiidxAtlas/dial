use super::*;
use serde_json::json;

#[test]
fn only_new_actions_and_conditioned_waits_are_owned_here() {
    assert!(is_page_action("click_at", &json!({})));
    assert!(is_page_action("wait", &json!({"text": "Saved"})));
    assert!(!is_page_action("wait", &json!({"selector": "#ready"})));
    assert!(!is_page_action("click", &json!({"selector": "#go"})));
    assert!(!is_page_action("wait", &json!({"url": null})));
    assert!(is_page_action("wait", &json!({"duration": 500})));
}

#[test]
fn action_arguments_are_validated() {
    let long_selector = "a".repeat(SELECTOR_MAX_BYTES + 1);
    let long_key = "k".repeat(KEY_MAX_BYTES + 1);
    for (action, args, accepted) in [
        ("mouse_move", json!({"x": 10, "y": -5.5}), true),
        ("click_at", json!({"x": 10}), false),
        ("click_at", json!({"x": "10", "y": 1}), false),
        ("click_at", json!({"x": 100001, "y": 1}), false),
        ("click_at", json!({"x": 1, "y": -100000}), true),
        ("wheel", json!({}), false),
        ("wheel", json!({"dy": 0}), true),
        ("scroll", json!({"selector": "#list"}), false),
        ("scroll", json!({"selector": "#list", "dx": 3}), true),
        ("mouse_down", json!({}), true),
        ("mouse_up", json!({"button": "right"}), true),
        ("click_at", json!({"x": 1, "y": 1, "button": "back"}), false),
        ("dblclick", json!({}), false),
        ("dblclick", json!({"selector": ""}), false),
        ("count", json!({"selector": "li"}), true),
        ("text", json!({}), true),
        ("html", json!({"selector": long_selector}), false),
        ("drag", json!({"selector": "#a"}), false),
        ("drag", json!({"selector": "#a", "target": "#b"}), true),
        ("attr", json!({"selector": "a"}), false),
        ("attr", json!({"selector": "a", "name": "href"}), true),
        ("highlight", json!({"selector": "p"}), true),
        (
            "highlight",
            json!({"selector": "p", "duration": 10000}),
            true,
        ),
        (
            "highlight",
            json!({"selector": "p", "duration": 10001}),
            false,
        ),
        ("highlight", json!({"selector": "p", "duration": -1}), false),
        ("key_down", json!({"key": "Shift"}), true),
        ("key_up", json!({}), false),
        ("key_down", json!({"key": long_key}), false),
        ("wait", json!({"url": "/dashboard"}), true),
        ("wait", json!({"response": "/api/save"}), true),
        (
            "wait",
            json!({"text": "Saved", "selector": "#status"}),
            true,
        ),
        ("wait", json!({"url": "/a", "response": "/b"}), false),
        ("wait", json!({"url": "/a", "selector": "#x"}), false),
        ("wait", json!({"response": "/b", "text": "x"}), false),
        ("wait", json!({"url": ""}), false),
        ("wait", json!({"text": "Saved", "state": "visible"}), false),
        ("wait", json!({"duration": 6000}), true),
        ("wait", json!({"duration": 10001}), false),
        ("wait", json!({"duration": -1}), false),
        ("wait", json!({"duration": 100, "selector": "#x"}), false),
        ("wait", json!({"duration": 100, "text": "x"}), false),
    ] {
        assert_eq!(validate(action, &args).is_ok(), accepted, "{action} {args}");
    }
}

#[test]
fn styles_props_are_bounded_css_names() {
    assert!(validate("styles", &json!({"selector": "p"})).is_ok());
    assert!(validate("styles", &json!({"selector": "p", "props": []})).is_err());
    assert!(validate("styles", &json!({"selector": "p", "props": ["color; x"]})).is_err());
    assert!(validate("styles", &json!({"selector": "p", "props": ["--brand-1"]})).is_ok());
    let too_many: Vec<String> = (0..=STYLE_PROPERTIES_MAX)
        .map(|i| format!("p{i}"))
        .collect();
    assert!(validate("styles", &json!({"selector": "p", "props": too_many})).is_err());
}
