//! Native Windows ConPTY, not redirected stdio or an emulated Unix terminal.

#[cfg(windows)]
mod conpty;

// Register this exact selector on every host so invoking it cannot silently pass with zero
// tests selected on a non-Windows host. CI uses the separate Cargo-built case below.
#[test]
#[ignore = "requires native Windows and DIAL_CANDIDATE_BIN pointing to the exact release executable"]
fn candidate_private_interactive_conpty() -> anyhow::Result<()> {
    #[cfg(windows)]
    return conpty::qualify_candidate();
    #[cfg(not(windows))]
    anyhow::bail!("candidate qualification needs native Windows ConPTY, not a cross-build")
}

#[cfg(windows)]
#[test]
fn private_interactive_conpty() -> anyhow::Result<()> {
    conpty::exercise(std::path::Path::new(env!("CARGO_BIN_EXE_dial")))
}

#[cfg(windows)]
#[test]
fn interactive_edit_review_restore() -> anyhow::Result<()> {
    conpty::review(std::path::Path::new(env!("CARGO_BIN_EXE_dial")))
}
