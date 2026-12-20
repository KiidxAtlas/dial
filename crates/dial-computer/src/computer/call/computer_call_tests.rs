use super::*;
use serde_json::json;

fn step(method: &str, args: Vec<Value>) -> ComputerCallStep {
    ComputerCallStep {
        method: method.into(),
        args,
    }
}

#[test]
fn browser_inspection_cannot_chain_input() {
    for method in ["help", "browser.tabs", "browser.capabilities"] {
        let inspect = step(method, vec![]);
        assert_eq!(
            is_read_only_computer_call(std::slice::from_ref(&inspect)),
            Ok(true)
        );
        assert!(validate_chain(&[inspect, step("activate", vec![])]).is_err());
    }
}

#[test]
fn computer_call_read_only_classification() {
    assert_eq!(
        is_read_only_computer_call(&[step("screenshot", vec![])]),
        Ok(true)
    );
    assert_eq!(
        is_read_only_computer_call(&[step("click", vec![json!(1), json!(2)])]),
        Ok(false)
    );
    assert_eq!(
        is_read_only_computer_call(&[step("window", vec![json!(7)]), step("ax", vec![])]),
        Ok(true)
    );
    assert_eq!(
        is_read_only_computer_call(&[step("window", vec![json!(7)]), step("raise", vec![])]),
        Ok(false)
    );
}

#[test]
fn capture_alias_uses_screenshot_validation_policy_and_rendering() {
    for root in [None, Some("window"), Some("display"), Some("ref")] {
        let chain = |method| {
            let mut steps = Vec::new();
            if let Some(root) = root {
                steps.push(json!({"method": root, "args": ["7"]}));
            }
            steps.push(json!({"method": method, "args": [{"silent": true}]}));
            serde_json::from_value::<Vec<ComputerCallStep>>(json!(steps)).unwrap()
        };
        let alias = chain("capture");
        let canonical = chain("screenshot");
        assert_eq!(
            is_read_only_computer_call(&alias),
            is_read_only_computer_call(&canonical)
        );
        assert_eq!(
            render_computer_call(&alias),
            render_computer_call(&canonical)
        );
        assert_eq!(validate_chain(&alias).is_ok(), root != Some("ref"));
    }
}

#[test]
fn computer_call_rejects_invalid_chains() {
    assert!(validate_chain(&[]).is_err());
    assert!(validate_chain(&[step("nope", vec![])]).is_err());
    assert!(validate_chain(&[step("apps.list", vec![]), step("x", vec![])]).is_err());
    assert!(
        validate_chain(&[
            step("window", vec![json!(1)]),
            step("ax", vec![]),
            step("ax", vec![]),
        ])
        .is_err()
    );
}

#[test]
fn apps_namespace_error_explains_the_direct_call_shape() {
    let error = validate_chain(&[step("apps", vec![])]).unwrap_err();
    assert!(error.contains(r#""method":"apps.list""#), "{error}");
    assert_eq!(
        is_read_only_computer_call(&[step("apps.list", vec![])]),
        Ok(true)
    );
    assert_eq!(
        is_read_only_computer_call(&[step("apps.open", vec![])]),
        Ok(false)
    );
}

#[test]
fn computer_call_renders_literals() {
    let rendered =
        render_computer_call(&[step("click", vec![json!(10), json!({"button": "left"})])]).unwrap();
    assert_eq!(
        rendered,
        r#"return await desktop.click(10, JSON.parse("{\"button\":\"left\"}"));"#
    );
    let two =
        render_computer_call(&[step("window", vec![json!(3)]), step("raise", vec![])]).unwrap();
    assert_eq!(two, "return await (await desktop.window(3)).raise();");
}
