use super::*;

fn output(success: bool, stdout: &str, stderr: &str) -> RunOutput {
    RunOutput {
        success,
        stdout: stdout.into(),
        stderr: stderr.into(),
    }
}

#[test]
fn a_missing_connection_is_a_status_and_a_broken_run_is_an_error() {
    let report = r#"{"connected":false,"port":9224,"message":"no relay is listening"}"#;
    let status = parse_status(&output(false, report, "")).unwrap();
    assert!(!status.connected);
    assert_eq!(status.message, "no relay is listening");
    assert_eq!(
        parse_status(&output(false, "", "cannot read the token")).unwrap_err(),
        "cannot read the token"
    );
}

#[test]
fn only_a_rejected_json_flag_falls_back_to_plain_output() {
    let old = "error: unexpected argument '--json' found";
    assert!(rejects_json(&output(false, "", old)));
    assert!(!rejects_json(&output(false, "", "error: port in use")));
    assert!(!rejects_json(&output(true, "", old)));
}

#[test]
fn the_folder_is_read_from_the_install_report() {
    let folder = std::env::temp_dir().join("a b").join("browser-extension");
    let text = format!(
        "Installed the Dial browser extension to:\n  {}\nLoad it once: open chrome://extensions\n",
        folder.display()
    );
    assert_eq!(parse_folder(&text), Some(folder));
    assert_eq!(
        parse_folder("Installed the Dial browser extension to:\n  relative"),
        None
    );
    assert_eq!(parse_folder("something else"), None);
}
