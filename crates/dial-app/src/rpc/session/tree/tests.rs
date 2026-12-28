use super::*;

fn node(id: &str, parent: Option<&str>, kind: TreeNodeKind, current: bool) -> TreeNode {
    TreeNode {
        id: id.into(),
        parent: parent.map(Into::into),
        depth: usize::from(parent.is_some()),
        kind,
        text: format!("text of {id}"),
        label: (id == "b").then(|| "checkpoint".into()),
        ts: "2026-11-25T08:00:00Z".into(),
        on_active_branch: current,
        current,
        children: 0,
    }
}

#[test]
fn tree_rows_keep_order_links_and_where_the_conversation_stands() {
    let rows = nodes(&[
        node("a", None, TreeNodeKind::User, false),
        node("b", Some("a"), TreeNodeKind::Assistant, true),
        node("c", Some("a"), TreeNodeKind::Summary, false),
    ]);
    let rows = rows.as_array().unwrap();
    let ids: Vec<&str> = rows.iter().map(|r| r["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["a", "b", "c"]);
    assert!(rows[0]["parent"].is_null());
    assert_eq!(rows[1]["parent"], "a");
    assert_eq!(rows[1]["depth"], 1);
    assert_eq!(rows[0]["kind"], "user");
    assert_eq!(rows[2]["kind"], "summary");
    assert_eq!(rows[1]["label"], "checkpoint");
    assert!(rows[0]["label"].is_null());
    assert_eq!(rows[1]["current"], true);
    assert_eq!(rows[2]["on_active_branch"], false);
}

#[test]
fn comparison_follows_siblings_and_never_restores_workspace_or_reuses_checks() {
    let project = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let root = project.path().canonicalize().unwrap();
    let cp = Checkpoints::new(state.path().join("history"), root.clone()).unwrap();
    let mut session = Session::ephemeral();
    let base = session
        .append(json!({"role":"user","content":"base"}))
        .unwrap();
    let turn = cp.begin_conversation_turn("edit", session.id()).unwrap();
    let target = session.append(json!({"role":"user","content":"old","dial_checkpoint":{"session":session.id(),"turn":turn}})).unwrap();
    let path = root.join("file");
    cp.before_write(&path).unwrap();
    std::fs::write(&path, "saved").unwrap();
    cp.settle_changes();
    cp.seal_review(turn).unwrap();
    let answer = session
        .append(json!({"role":"assistant","content":"original".repeat(200)}))
        .unwrap();
    session.settle_turn(json!({"outcome":"completed","checkpoint_turn":turn,"changed_files":["file","other",".env","../outside"],"recorded_checks":[{"name":"test","status":"passed","reused":true}],"checks_current":true})).unwrap();
    session.navigate_to(&target).unwrap();
    let current = session.append(json!({"role":"user","content":"new","dial_checkpoint":{"session":"foreign","turn":turn}})).unwrap();
    session
        .append(json!({"role":"assistant","content":"alternative"}))
        .unwrap();
    session
        .settle_turn(json!({"outcome":"completed","checkpoint_turn":turn,"changed_files":["file"]}))
        .unwrap();
    let listing = snapshot(&session, None, None).unwrap();
    assert!(listing.get("comparison").is_none());
    let compare = || snapshot(&session, Some(&cp), Some(&target)).unwrap()["comparison"].clone();
    let result = compare();
    assert_eq!(result["common_ancestor_id"], base);
    assert_eq!(result["selected_only"], 1);
    assert_eq!(result["active_only"], 1);
    assert_eq!(result["answer"]["entry_id"], answer);
    assert_eq!(result["answer"]["truncated"], true);
    assert_eq!(result["checks_current"], true);
    assert_eq!(result["active"]["answer"]["truncated"], false);
    assert_eq!(result["active"]["entry_id"], current);
    assert_eq!(result["active"]["answer"]["text"], "alternative");
    assert!(result["active"]["files"].is_null());
    assert!(result["active"]["checks"].is_null());
    assert_eq!(
        result["files"],
        json!([{"path":"file","workspace":"matches"},{"path":"other","workspace":"unknown"}])
    );
    assert_eq!(result["truncated"], true);
    assert_eq!(result["checks"][0]["status"], "passed");
    assert_eq!(result["checks"][0]["reused"], true);
    std::fs::write(&path, "later").unwrap();
    assert_eq!(compare()["files"][0]["workspace"], "differs");
    assert_eq!(snapshot(&session, None, None).unwrap(), listing);
    assert!(snapshot(&session, None, Some("missing")).is_err());
    assert!(session.is_tree_answer(&answer));
    assert!(!session.after_tree_navigation());
    assert!(session.navigate_to(&answer).unwrap().moved);
    assert!(session.after_tree_navigation());
    assert_eq!(
        session.control_state()["turn_summary"]["checks_current"],
        false
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "later");
}
