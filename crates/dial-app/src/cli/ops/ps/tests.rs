use super::*;
use serde_json::json;

#[test]
fn parses_valid_pid_and_rejects_others() {
    assert_eq!(parse_pid("42"), Ok(42));
    for bad in ["1", "0", "-4", "web"] {
        assert!(parse_pid(bad).is_err(), "{bad}");
    }
}

#[test]
fn following_prints_only_new_output() {
    assert_eq!(appended("a\nb\n", "a\nb\nc\n"), "c\n");
    // The bounded tail dropped its first line.
    assert_eq!(appended("a\nb\n", "b\nc\n"), "c\n");
    assert_eq!(appended("a\n", "a\n"), "");
    assert_eq!(appended("", "new\n"), "new\n");
    assert_eq!(appended("old\n", "é\n"), "é\n");
}

#[test]
fn finds_row_by_pid() {
    let rows = vec![json!({"pid": 7, "kind": "models"}), json!({"pid": 9})];
    assert_eq!(find_row(&rows, 9).unwrap()["pid"], 9);
    assert!(find_row(&rows, 3).is_err());
}

#[test]
fn formats_bytes_with_units() {
    assert_eq!(format_bytes(None), "-");
    assert_eq!(format_bytes(Some(512)), "512 B");
    assert_eq!(format_bytes(Some(1536)), "1.5 KiB");
    assert_eq!(format_bytes(Some(3 * 1024 * 1024)), "3.0 MiB");
}

#[test]
fn table_has_header_and_aligned_rows() {
    let rows = vec![json!({
        "pid": 42,
        "kind": "models",
        "phase": "running",
        "memory_bytes": 1048576,
        "cpu_percent": 1.5,
        "model": "mlx-model",
    })];
    let pipe = Style {
        color: false,
        ascii: false,
        width: None,
    };
    let table = format_table(&pipe, &rows);
    let lines: Vec<&str> = table.lines().collect();
    assert_eq!(lines.len(), 2);
    assert!(lines[0].starts_with("PID"));
    assert!(lines[1].contains("42"));
    assert!(lines[1].contains("1.0 MiB"));
    assert!(lines[1].ends_with("mlx-model"));
}

#[test]
fn label_prefers_model_then_project() {
    assert_eq!(label(&json!({"model": "m", "project": "p"})), "m");
    assert_eq!(label(&json!({"model": "", "project": "p"})), "p");
    assert_eq!(label(&json!({})), "-");
}
