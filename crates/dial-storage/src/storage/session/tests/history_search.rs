use super::*;

#[test]
fn hit_identity_and_preview_survive_appends_and_cache_rebuild_without_journal_mutation() {
    let e = env();
    let mut session = new_session(&e);
    let id = session.append(user("before platypus after")).unwrap();
    let path = session.path().unwrap().to_owned();
    let before = fs::read(&path).unwrap();
    let hit = Session::search(&e.layout, "platypus", 10)
        .unwrap()
        .remove(0);
    assert_eq!(hit.entry_id, id);
    assert_eq!(hit.preview, "before platypus after");
    assert_eq!(
        fs::read(&path).unwrap(),
        before,
        "search must never append a branch or resume marker"
    );
    session.append(assistant("a newer answer")).unwrap();
    session
        .set_additional_dirs(&[e._home.path().join("new-root")])
        .unwrap();
    let hit = Session::search(&e.layout, "platypus", 10)
        .unwrap()
        .remove(0);
    assert_eq!(hit.entry_id, id);
    assert_eq!(hit.preview, "before platypus after");
}

#[test]
fn session_search_filters_before_fallback_grouping_and_context() {
    let e = env();
    let mut active = new_session(&e);
    active.append(user("platypus exact active")).unwrap();
    let mut past = new_session(&e);
    past.append(user("first neighbor")).unwrap();
    past.append(json!({"role":"tool","tool_call_id":"a","content":"platypus exact hidden"}))
        .unwrap();
    past.append(user("platypus target")).unwrap();
    past.append(assistant("second neighbor")).unwrap();
    past.append(user("platypus again")).unwrap();
    let args = json!({"query":"platypus exact", "exclude_current":true, "exclude_tools":true, "context":1, "group_by_session":true, "limit":1});
    for result in [
        session_search_tool::call_in_session(&e.layout, &args, Some(active.id())),
        session_search_tool::call_owned(Some(&e.layout), &active, &args),
    ] {
        assert!(!result.is_error, "{}", result.text);
        for expected in [
            past.id(),
            "2 match(es)",
            "first neighbor",
            "second neighbor",
        ] {
            assert!(result.text.contains(expected), "{}", result.text);
        }
        assert!(
            !result.text.contains("hidden") && !result.text.contains("active"),
            "{}",
            result.text
        );
    }
    let selected = session_search_tool::call(
        &e.layout,
        &json!({"query":"platypus", "roles":["tool"], "session_id":past.id(), "context":3}),
    );
    assert!(selected.text.contains("hidden"), "{}", selected.text);
    assert!(!selected.text.contains("neighbor"));
    let grouped = session_search_tool::call(
        &e.layout,
        &json!({"query":"platypus", "roles":["user"], "group_by_session":true, "limit":2}),
    );
    for id in [past.id(), active.id()] {
        assert_eq!(grouped.text.matches(id).count(), 1, "{}", grouped.text);
    }
    let other = session_search_tool::call(
        &e.layout,
        &json!({"query":"platypus", "session_id":"' OR 1=1 --"}),
    );
    assert!(!other.is_error && !other.text.contains("platypus"));
}

#[test]
fn session_search_rejects_ambiguous_filters_without_widening_access() {
    let e = env();
    let active = new_session(&e);
    for args in [
        json!({"query":"x","roles":[]}),
        json!({"query":"x","roles":["system"]}),
        json!({"query":"x","roles":["tool"],"exclude_tools":true}),
        json!({"query":"x","exclude_current":true,"session_id":active.id()}),
        json!({"query":"x","context":4}),
        json!({"query":"x","exclude_tools":"true"}),
        json!({"query":"","history":true,"session_id":active.id()}),
    ] {
        assert!(
            session_search_tool::call_owned(Some(&e.layout), &active, &args).is_error,
            "{args}"
        );
        assert!(
            session_search_tool::call_in_session(&e.layout, &args, Some(active.id())).is_error,
            "{args}"
        );
    }
    assert!(
        session_search_tool::call(&e.layout, &json!({"query":"x","exclude_current":true})).is_error
    );
}
