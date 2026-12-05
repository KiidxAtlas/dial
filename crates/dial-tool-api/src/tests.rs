use super::*;
use serde_json::json;
use std::fs;
use std::path::Path;

#[test]
fn pagination_clamps_offsets_and_reports_truncation() {
    let page1 = PagedResult::paginate(vec![10, 20, 30, 40, 50], PageRequest::new(0, 2));
    assert_eq!(page1.items, vec![10, 20]);
    assert_eq!(page1.total, 5);
    assert!(page1.truncated);
    assert_eq!(page1.next_offset, Some(2));

    let last = PagedResult::paginate(vec![10, 20, 30], PageRequest::new(2, 5));
    assert_eq!(last.items, vec![30]);
    assert!(!last.truncated);
    assert_eq!(last.next_offset, None);

    let past_end = PagedResult::paginate(vec![1, 2], PageRequest::new(99, 10));
    assert!(past_end.items.is_empty());
    assert_eq!(past_end.offset, 2);
    assert!(!past_end.truncated);
}

#[test]
fn scoped_path_blocks_traversal_and_project_root_resolver_finds_nested_manifest() {
    let tmp = tempfile::tempdir().unwrap();
    let nested = tmp.path().join("apps/desktop/src-tauri");
    fs::create_dir_all(&nested).unwrap();
    fs::write(nested.join("Cargo.toml"), "[package]\nname = \"demo\"\n").unwrap();
    let leaf = nested.join("main.rs");
    fs::write(&leaf, "fn main() {}\n").unwrap();

    assert!(ScopedPath::resolve(tmp.path(), Path::new("../../etc/passwd")).is_err());
    // Non-existent nested path under workspace root resolves inside canonical root.
    let new_leaf = ScopedPath::resolve(tmp.path(), Path::new("apps/new_dir/new_file.rs")).unwrap();
    assert_eq!(new_leaf.relative(), Path::new("apps/new_dir/new_file.rs"));
    #[cfg(unix)]
    {
        let outside = tempfile::tempdir().unwrap();
        let dangling = tmp.path().join("dangling_escape");
        std::os::unix::fs::symlink(outside.path().join("nonexistent"), &dangling).unwrap();
        assert!(ScopedPath::resolve(tmp.path(), Path::new("dangling_escape")).is_err());
        assert!(ScopedPath::resolve(tmp.path(), Path::new("dangling_escape/child")).is_err());
    }

    let found = ProjectRootResolver::find_root(tmp.path(), &leaf, ProjectEcosystem::Rust);
    assert_eq!(
        found.as_deref(),
        Some(nested.canonicalize().unwrap().as_path())
    );
}

#[test]
fn resource_claims_and_contract_hashes_are_deterministic() {
    let r1 = ResourceClaim::read("Cargo.toml");
    let r2 = ResourceClaim::read("Cargo.toml");
    let w1 = ResourceClaim::write("Cargo.toml");
    assert!(!r1.conflicts_with(&r2));
    assert!(r1.conflicts_with(&w1));
    assert!(w1.conflicts_with(&w1));

    let h1 =
        schema_contract_hash(&json!({"type": "object", "properties": {"a": {"type": "string"}}}));
    let h2 =
        schema_contract_hash(&json!({"type": "object", "properties": {"a": {"type": "string"}}}));
    assert_eq!(h1, h2);
    assert_eq!(h1.len(), 64);
}
