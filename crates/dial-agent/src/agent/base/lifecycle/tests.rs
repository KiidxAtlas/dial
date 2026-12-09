use super::capability_prose;

fn names(list: &[&str]) -> Vec<String> {
    list.iter().map(|name| (*name).to_owned()).collect()
}

#[test]
fn capability_prose_names_only_tools_that_are_offered_or_loadable() {
    assert_eq!(capability_prose(&[], &[]), "");
    // Tools whose own descriptions carry their mechanics add no system prose.
    assert_eq!(
        capability_prose(&names(&["working_state", "task", "todo"]), &[]),
        ""
    );
    let all = capability_prose(&names(&["tool_search", "web_search", "web_fetch"]), &[]);
    // Discovery is stated once in the environment section, not repeated here.
    assert!(!all.contains("tool_search"), "{all}");
    // `web_fetch` is folded into `read` (http(s):// paths), so it is never named.
    for expected in ["use web_search;", "cite source URLs"] {
        assert!(all.contains(expected), "{expected}: {all}");
    }
    assert!(!all.contains("web_fetch"), "{all}");
    assert!(!all.contains("load web"), "{all}");
    let loadable = vec![("web_search".to_owned(), String::new())];
    let prose = capability_prose(&[], &loadable);
    assert!(prose.contains("load web_search first"), "{prose}");
    assert!(!prose.contains("tool_search"), "{prose}");
    let fetch_only = vec![("web_fetch".to_owned(), String::new())];
    assert_eq!(capability_prose(&[], &fetch_only), "");
}

#[test]
fn capability_prose_only_asks_to_load_web_tools_that_are_not_offered() {
    let loadable = vec![("web_fetch".to_owned(), String::new())];
    let prose = capability_prose(&names(&["web_search"]), &loadable);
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
        let prefix = agent.system_messages();
        let deferred = "`tools` action=load with names:[\"skill\"]";
        assert!(agent.system.contains(deferred));
        assert!(agent.skill_hint(name).unwrap().contains(deferred));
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
