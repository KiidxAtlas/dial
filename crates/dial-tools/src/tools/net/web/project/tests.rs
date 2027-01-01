use super::{Dependency, ToolContext, Workspace, resolve};
use crate::config::types::Config;
use crate::tools::testkit;
use std::fs;

fn lookup(ws: &Workspace, package: &str) -> Result<Dependency, String> {
    resolve(
        &ToolContext {
            workspace: ws,
            config: &Config::default(),
            mutation_authorizer: None,
            confirm: None,
        },
        package,
    )
}

const CARGO: &str = r#"[[package]]
name = "demo"
version = "1.2.3"
source = "registry+https://github.com/rust-lang/crates.io-index"
"#;

#[test]
fn only_unambiguous_public_releases_provide_search_context() {
    let (_dir, ws) = testkit::workspace();
    let path = ws.root().join("Cargo.lock");
    fs::write(&path, CARGO).unwrap();
    let dep = lookup(&ws, "demo").unwrap();
    assert_eq!((dep.ecosystem, dep.version.as_str()), ("cargo", "1.2.3"));
    for package in [
        "missing",
        "demo@1.2.3",
        "../demo",
        "demo extra",
        "@scope/../demo",
    ] {
        assert!(lookup(&ws, package).is_err(), "{package}");
    }
    for content in [
        CARGO.replace("github.com", "private.invalid"),
        CARGO.replace("1.2.3", "1.2.3+private"),
        CARGO.replace("1.2.3", "1.2.3-private"),
        CARGO.replace("1.2.3", "1.2.3 private"),
        format!("{CARGO}{}", CARGO.replace("1.2.3", "2.0.0")),
        "private = [".into(),
    ] {
        fs::write(&path, &content).unwrap();
        let error = lookup(&ws, "demo").unwrap_err();
        assert!(!error.contains("private"), "{content}");
    }
}

#[test]
fn npm_checks_scoped_tarballs_and_nested_conflicts() {
    let (_dir, ws) = testkit::workspace();
    let path = ws.root().join("package-lock.json");
    let lock = r#"{"packages": {
        "": {},
        "node_modules/@org/demo": {"version":"1.2.3","resolved":"https://registry.npmjs.org/@org/demo/-/demo-1.2.3.tgz"},
        "node_modules/a/node_modules/@org/demo": {"version":"1.2.3","resolved":"https://registry.npmjs.org/@org/demo/-/demo-1.2.3.tgz"}
    }}"#;
    fs::write(&path, lock).unwrap();
    let dep = lookup(&ws, "@org/demo").unwrap();
    assert_eq!((dep.ecosystem, dep.version.as_str()), ("npm", "1.2.3"));
    assert!(lookup(&ws, "demo").is_err());
    for content in [
        lock.replacen("1.2.3", "2.0.0", 2),
        lock.replace("npmjs.org", "npmjs.org.private.invalid"),
        lock.replace("/@org/demo/-/", "/alias/-/"),
        lock.replace("\"version\"", "\"private\":true,\"version\""),
    ] {
        fs::write(&path, &content).unwrap();
        assert!(lookup(&ws, "@org/demo").is_err(), "{content}");
    }
    fs::write(ws.root().join("Cargo.lock"), CARGO).unwrap();
    fs::write(path, lock.replace("@org/", "")).unwrap();
    assert!(lookup(&ws, "demo").is_err());
}

#[test]
fn protected_lockfile_cannot_supply_search_context() {
    let (_dir, ws) = testkit::workspace();
    let path = ws.root().join("Cargo.lock");
    fs::write(&path, CARGO).unwrap();
    let ws = ws.with_protected_paths(&[path]);
    assert!(lookup(&ws, "demo").is_err());
}
