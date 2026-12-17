use super::capability_prose;

fn names(list: &[&str]) -> Vec<String> {
    list.iter().map(|name| (*name).to_owned()).collect()
}

#[test]
fn capability_prose_names_only_tools_that_are_offered_or_loadable() {
    assert_eq!(capability_prose(&[], &[], false), "");
    // Tools whose own descriptions carry their mechanics add no system prose.
    assert_eq!(
        capability_prose(&names(&["working_state", "task", "todo"]), &[], false),
        ""
    );
    let all = capability_prose(
        &names(&["tool_search", "web_search", "web_fetch"]),
        &[],
        false,
    );
    // Discovery is stated once in the environment section, not repeated here.
    assert!(!all.contains("tool_search"), "{all}");
    // `web_fetch` is folded into `read` (http(s):// paths), so it is never named.
    for expected in ["use web_search;", "cite source URLs"] {
        assert!(all.contains(expected), "{expected}: {all}");
    }
    assert!(!all.contains("web_fetch"), "{all}");
    assert!(!all.contains("load web"), "{all}");
    let loadable = vec![("web_search".to_owned(), String::new())];
    let prose = capability_prose(&[], &loadable, false);
    assert!(prose.contains("load web_search first"), "{prose}");
    assert!(!prose.contains("tool_search"), "{prose}");
    let fetch_only = vec![("web_fetch".to_owned(), String::new())];
    assert_eq!(capability_prose(&[], &fetch_only, false), "");
    // When unloaded tools run on their first call, a loadable web tool is used directly.
    let direct = capability_prose(&[], &loadable, true);
    assert!(direct.contains("use web_search;"), "{direct}");
    assert!(!direct.contains("load "), "{direct}");
}

#[test]
fn capability_prose_only_asks_to_load_web_tools_that_are_not_offered() {
    let loadable = vec![("web_fetch".to_owned(), String::new())];
    let prose = capability_prose(&names(&["web_search"]), &loadable, false);
    assert!(prose.contains("use web_search;"), "{prose}");
    assert!(!prose.contains("load "), "{prose}");
    assert!(!prose.contains("mcp_servers"), "{prose}");
}

#[test]
fn skill_catalog_and_matched_hint_follow_the_callable_route() {
    use crate::agent::run::tool_exposure::default_offer_tests::with_default_agent;

    with_default_agent("[endpoint]\nbase_url='https://example.com/v1'", |agent| {
        let name = "quasar-review";
        let layout = agent.layout.as_ref().unwrap();
        let directory = layout.skills_dirs()[0].join(name);
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(
            directory.join("SKILL.md"),
            format!(
                "---\nname: {name}\ndescription: Review quasar calibration\n---\n# Procedure\n"
            ),
        )
        .unwrap();
        agent.parts.skills = super::skills::catalog_block(&super::skills::discover(layout));
        agent.rebuild_system();
        let deferred = "`tools` action=load with names:[\"skill\"]";
        // Unloaded tools run on their first call: the catalog and hint call `skill` directly.
        assert!(agent.advertise_direct_calls());
        let hint = agent.skill_hint(name).unwrap();
        assert!(hint.contains("`skill` action=load"), "{hint}");
        assert!(
            !hint.contains(deferred) && !agent.system.contains(deferred),
            "{hint}"
        );
        // Where that route is closed (plan mode), loading `skill` first is still required.
        agent.plan_mode = true;
        agent.rebuild_system();
        assert!(agent.system.contains(deferred));
        assert!(agent.skill_hint(name).unwrap().contains(deferred));
        agent.plan_mode = false;
        agent.rebuild_system();
        let prefix = agent.system_messages();
        agent.select_tools(&["skill".to_owned()], &[]).unwrap();
        let direct = agent.skill_hint(name).unwrap();
        assert!(direct.contains("`skill` action=load"), "{direct}");
        assert!(!direct.contains(deferred), "{direct}");
        assert_eq!(agent.system_messages(), prefix);

        // `skill_manage` exposes the same public controller but cannot load a skill's body.
        for allowed in [vec!["tool_search"], vec!["skill_manage", "tool_search"]] {
            agent.modes.launch.tools = Some(allowed.into_iter().map(str::to_owned).collect());
            agent.rebuild_system();
            assert!(agent.skill_hint(name).is_none());
            assert!(!agent.system.contains(name));
        }
    });
}
