use super::*;

#[test]
fn read_metadata_preserves_full_projection_and_refuses_partial_projection() {
    let full = format!(
        "[source.rs#1234]\n1:fn source() {{}}\n{READ_CONTEXT_PREFIX}lines 1-1 (Rust:function_item)\n"
    );
    assert_eq!(strip(&full).as_deref(), Some("fn source() {}\n"));
    assert!(!incomplete_projection(&full));
    let partial = format!(
        "[source.rs#1234]\n1:clipped …[line truncated]\n{PARTIAL_COVERAGE_PREFIX}0 requested rows not shown; 1 clipped]\n"
    );
    assert!(strip(&partial).is_none());
    assert!(incomplete_projection(&partial));
}
