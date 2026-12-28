use super::*;

fn code(error: anyhow::Error) -> ErrorCode {
    error
        .downcast_ref::<super::super::super::RequestError>()
        .map_or(ErrorCode::Failed, |refused| refused.code)
}

#[test]
fn a_scan_needs_consent_and_maps_to_one_target() {
    for (params, expected) in [
        (json!({}), ErrorCode::InvalidParams),
        (json!({"confirm": false}), ErrorCode::Refused),
        (
            json!({"confirm": true, "base": " "}),
            ErrorCode::InvalidParams,
        ),
        (
            json!({"confirm": true, "head": "x"}),
            ErrorCode::InvalidParams,
        ),
    ] {
        assert_eq!(code(scan_args(&params).unwrap_err()), expected, "{params}");
    }
    for (params, target) in [
        (json!({"confirm": true}), "repository"),
        (json!({"confirm": true, "include": ["src"]}), "scoped_path"),
        (
            json!({"confirm": true, "base": "main", "include": ["src"]}),
            "ref_diff",
        ),
    ] {
        assert_eq!(scan_args(&params).unwrap()["target"], target, "{params}");
    }
}

#[test]
fn reports_and_decisions_refuse_unusable_requests() {
    let dir = tempfile::tempdir().unwrap();
    let config = Config {
        user_dir: dir.path().join("user"),
        project_root: dir.path().join("repo"),
        ..Config::default()
    };
    std::fs::create_dir(&config.project_root).unwrap();
    assert_eq!(
        code(report(&config, &Value::Null).unwrap_err()),
        ErrorCode::Refused
    );
    let init = std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(&config.project_root)
        .status()
        .unwrap();
    assert!(init.success());
    assert_eq!(report(&config, &Value::Null).unwrap(), json!({"scans": []}));
    let unknown = json!({"scan": "secscan_none"});
    assert_eq!(
        code(report(&config, &unknown).unwrap_err()),
        ErrorCode::Refused
    );
    let bad = json!({"scan": "s", "finding": "f", "status": "ignored"});
    assert_eq!(
        code(disposition(&config, &bad).unwrap_err()),
        ErrorCode::InvalidParams
    );
}
