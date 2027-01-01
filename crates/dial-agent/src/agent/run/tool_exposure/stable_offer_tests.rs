use super::default_offer_tests::{load_tools, with_default_agent as with_agent};
use super::*;

const HOSTED: &str = "[endpoint]\nbase_url='https://example.com/v1'";

#[test]
fn active_eval_helper_examples_match_the_selected_language() {
    for mode in ["python", "javascript", "both"] {
        super::default_offer_tests::with_agent(
            &format!("[eval]\ndefault_language='{mode}'"),
            |agent| {
                agent.activate_tools(&["eval".into()]).unwrap();
                let prompt = format!("{:?}", agent.system_messages());
                assert_eq!(
                    prompt.contains("await dial.search(prop, {gen})"),
                    mode == "javascript"
                );
                assert_eq!(
                    prompt.contains("dial.search(prop, gen)"),
                    mode != "javascript"
                );
            },
        );
    }
}

#[test]
fn projected_eval_defaults_language_but_still_requires_code_for_cells() {
    for profile in [HOSTED, "[assistance]\nlean_local=true"] {
        for (mode, py, js) in [
            ("python", true, false),
            ("javascript", false, true),
            ("both", true, true),
        ] {
            with_agent(
                &format!("{profile}\n[eval]\ndefault_language='{mode}'"),
                |agent| {
                    let mut tools = agent.schemas(&["eval".into()]).unwrap();
                    crate::agent::run::public_tools::project(&mut tools);
                    let function = &tools[0]["function"];
                    let params = &function["parameters"];
                    for (args, valid) in [
                        (json!({"code":"for s in skills: print(s)"}), true),
                        (json!({"action":"eval","language":"py"}), false),
                        (json!({"action":"eval","code":"1"}), true),
                        (json!({"action":"eval"}), false),
                        (json!({"language":"ruby","code":"1"}), false),
                        (json!({"language":"py","code":"1"}), py),
                        (json!({"action":"eval","language":"js","code":"1"}), js),
                        (json!({"action":"status"}), true),
                        (json!({"action":"reset"}), true),
                        (json!({"action":"cancel"}), true),
                    ] {
                        assert_eq!(
                            crate::runtime::schema::validate(params, &args).is_ok(),
                            valid,
                            "{profile}: {args}"
                        );
                    }
                    // Some providers strip root alternatives and property descriptions.
                    let help = function["description"].as_str().unwrap();
                    assert!(help.contains("tool.schemas"));
                    assert_eq!(help.contains("Python"), py, "{help}");
                    assert_eq!(help.contains("JavaScript"), js, "{help}");
                    let prompt = format!("{:?}", agent.system_messages());
                    assert_eq!(prompt.contains("Eval launchers: Python"), py);
                    assert_eq!(
                        prompt.contains("JavaScript resolved")
                            || prompt.contains("JavaScript not found"),
                        js
                    );
                    // The compact unattended text replaces the full one; both state the fence.
                    for unattended in [false, true] {
                        agent.modes.launch.unattended = unattended;
                        let tools = agent.schemas(&["eval".into()]).unwrap();
                        let help = tools[0]["function"]["description"].as_str().unwrap();
                        assert!(
                            help.contains(crate::tools::exec::eval::NO_SUBPROCESS_GUIDANCE),
                            "unattended={unattended}: {help}"
                        );
                    }
                },
            );
        }
    }
}

#[test]
fn notebook_recovery_is_callable_within_the_stable_budget_and_on_small_window_retries() {
    let notebook = "[compaction]\nexperimental_context_management=true";
    for profile in [
        HOSTED,
        "context_window=8192",
        "context_window=8192\n[harness]\ntools=['read','bash']",
    ] {
        with_agent(&format!("{profile}\n{notebook}"), |agent| {
            for lean in [false, true] {
                agent.lean_tools = lean;
                let schemas = agent.schemas(&agent.offered()).unwrap();
                for name in ["context_notes", "new_context", "session_search"] {
                    let schema = schemas
                        .iter()
                        .find(|s| s["function"]["name"] == name)
                        .unwrap_or_else(|| panic!("missing {name} on {profile}, lean={lean}"));
                    if name == "session_search" {
                        assert_eq!(
                            schema["function"]["parameters"]["properties"]["history"]["type"],
                            "boolean"
                        );
                    }
                }
                if agent.stable_tool_offer() {
                    assert!(
                        serde_json::to_vec(&schemas).unwrap().len() <= agent.core_schema_budget()
                    );
                }
                let mut public = schemas;
                crate::agent::run::public_tools::project(&mut public);
                let mut recovery = crate::llm::ToolCall {
                    id: "notebook-recovery".into(),
                    name: "memory".into(),
                    arguments: json!({"action":"session","query":"","history":true,"all_branches":true}),
                    malformed_arguments: false,
                };
                crate::agent::run::public_tools::decode(&mut recovery, &public).unwrap();
                assert_eq!(recovery.name, "session_search");
                assert_eq!(
                    recovery.arguments,
                    json!({"query":"","history":true,"all_branches":true})
                );
            }
            agent.modes.launch.tools = Some(["read".to_owned()].into());
            assert!(!agent.offered().iter().any(|tool| matches!(
                tool.as_str(),
                "new_context" | "context_notes" | "session_search"
            )));
        });
    }
    with_agent(HOSTED, |agent| {
        assert!(!agent.offered().iter().any(|tool| matches!(
            tool.as_str(),
            "new_context" | "context_notes" | "session_search"
        )));
    });
}

#[test]
fn local_routine_search_does_not_need_a_tool_load_round() {
    // The larger hashline schema puts the same 12 KiB offer under more pressure.
    for edit in ["replace", "hashline"] {
        with_agent(
            &format!("[assistance]\nlean_local=false\n[edit]\nmode='{edit}'"),
            |agent| {
                let offered = agent.offered_with_eval_readiness(false, || false);
                // Across three independent workflows, count the ones whose requested tool
                // would need a separate loading request. This is not a model latency measure.
                let needs_load = ["grep", "glob", "find"]
                    .into_iter()
                    .filter(|tool| !offered.iter().any(|name| name == tool))
                    .collect::<Vec<_>>();
                let bytes = serde_json::to_vec(&agent.schemas(&offered).unwrap())
                    .unwrap()
                    .len();
                eprintln!(
                    "{edit}: {} load rounds across three searches, {bytes} schema bytes",
                    needs_load.len()
                );
                assert!(needs_load.is_empty(), "{edit}: missing {needs_load:?}");
                assert!(bytes <= Agent::CORE_SCHEMA_BYTES, "{edit}: {bytes} bytes");
            },
        );
    }
}

#[test]
fn lean_local_offers_the_edit_loop_without_loading_specialists() {
    with_agent("context_window=128000", |agent| {
        let offered = agent.offered();
        for name in ["read", "grep", "write", "edit", "verify", "tool_search"] {
            assert!(
                offered.iter().any(|tool| tool == name),
                "{name}: {offered:?}"
            );
        }
        assert!(!offered.iter().any(|tool| tool == "git"));
        assert!(
            agent
                .discoverable_tools(&offered)
                .iter()
                .any(|(name, _)| name == "git")
        );
        let prompt = format!("{:?}", agent.system_messages());
        assert!(prompt.contains("Cover every stated requirement and update callers and docs."));
        assert!(prompt.contains("Once settled, run one short check"));
    });
}

#[test]
fn snapcompact_requires_layer_recovery_not_notebook_tools() {
    with_agent("[compaction.snapcompact]\noverlay=true", |agent| {
        let schemas = agent.schemas(&agent.offered()).unwrap();
        let search = schemas
            .iter()
            .find(|s| s["function"]["name"] == "session_search")
            .unwrap();
        assert!(
            search["function"]["parameters"]["properties"]["view"]["enum"]
                .as_array()
                .unwrap()
                .contains(&json!("layers"))
        );
        assert!(
            !schemas
                .iter()
                .any(|s| s["function"]["name"] == "new_context")
        );
    });
}

#[test]
fn enabled_interactive_questions_fit_without_crowding_out_hosted_core_capabilities() {
    with_agent(&format!("{HOSTED}\n[ask]\nenabled=true"), |agent| {
        // Exercise the largest ordinary hosted offer regardless of the test host's runtimes.
        let offered = agent.offered_with_eval_readiness(false, || true);
        for name in [
            "ask", "read", "write", "edit", "bash", "find", "grep", "glob", "eval", "bg", "task",
            "message",
        ] {
            assert!(
                offered.iter().any(|tool| tool == name),
                "{name}: {offered:?}"
            );
        }
        assert!(
            serde_json::to_vec(&agent.schemas(&offered).unwrap())
                .unwrap()
                .len()
                <= Agent::HOSTED_CORE_SCHEMA_BYTES
        );
        agent.modes.launch.tools = Some(["read".to_owned(), "grep".to_owned()].into());
        assert!(!agent.offered().iter().any(|name| name == "find"));
    });
}

#[test]
fn automatic_find_respects_harness_selection_and_initial_budget() {
    for (overlay, expect_find) in [
        ("[harness]\ntools=['read','grep','glob']", false),
        ("[harness]\ntools=['read','find']", true),
        ("[assistance]\ninitial_tool_limit=3", false),
    ] {
        with_agent(&format!("{HOSTED}\n{overlay}"), |agent| {
            let offered = agent.offered();
            assert_eq!(
                offered.iter().any(|name| name == "find"),
                expect_find,
                "{overlay}: {offered:?}"
            );
        });
    }
}

#[test]
fn automatic_eval_exposure_can_be_ablated_without_refusing_an_explicit_load() {
    with_agent("[eval]\nauto_offer=false", |agent| {
        assert!(!agent.offered().iter().any(|name| name == "eval"));
        let output = load_tools(agent, json!({"names":["eval"]}));
        assert!(!output.is_error, "{}", output.text);
        assert!(agent.offered().iter().any(|name| name == "eval"));
    });
}

#[test]
fn missing_eval_interpreters_are_disclosed_before_loading_or_generating_code() {
    with_agent(
        "[eval]\ndefault_language='both'\nnode='/missing-dial-test-node'\n[kernel]\npython='/missing-dial-test-python'",
        |agent| {
            let before = agent.system_messages();
            let text = format!("{before:?}");
            if tools::exec::eval::embedded_js_available() {
                // The embedded engine keeps JavaScript resolved, so only Python can be missing.
                assert!(text.contains("JavaScript resolved"), "{text}");
                assert!(text.contains("Python not found"), "{text}");
                let containment = tools::exec::eval::prepare_containment();
                let catalog = agent.tool_catalog().unwrap();
                let readiness = &catalog.get("eval").unwrap().readiness;
                match containment {
                    Ok(()) => assert!(!matches!(
                        readiness,
                        tools::surface::catalog::Readiness::MissingPrerequisite { .. }
                    )),
                    // Without OS containment the only missing prerequisite is containment itself.
                    Err(reason) => assert!(
                        matches!(
                            readiness,
                            tools::surface::catalog::Readiness::MissingPrerequisite { reason: shown }
                                if *shown == reason
                        ),
                        "{readiness:?}"
                    ),
                }
                return;
            }
            assert!(text.contains("JavaScript not found"), "{text}");
            assert!(text.contains("Python not found"), "{text}");
            let result = search(agent, json!({"query":"select:eval"}));
            assert!(!result.is_error, "{}", result.text);
            let entries: Value = serde_json::from_str(&result.text).unwrap();
            assert_eq!(
                entries[0]["readiness"]["state"], "missing_prerequisite",
                "{entries}"
            );
            let catalog = agent.tool_catalog().unwrap();
            assert!(matches!(
                catalog.get("eval").unwrap().readiness,
                tools::surface::catalog::Readiness::MissingPrerequisite { .. }
            ));
            assert!(
                !load_tools(agent, json!({"names":["eval"]})).is_error,
                "loading preserves status/reset/cancel even without interpreters"
            );
            assert_eq!(
                agent.system_messages(),
                before,
                "loading must not churn the prefix"
            );
        },
    );
}

#[test]
fn contributor_docs_state_the_enforced_hosted_budget() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let budget = format!("{} KiB", Agent::HOSTED_CORE_SCHEMA_BYTES / 1024);
    for (file, sentence) in [
        ("CONTRIBUTING.md", format!("schema budget ({budget})")),
        (
            "ARCHITECTURE.md",
            format!("serialized byte budget ({budget} on hosted"),
        ),
    ] {
        let text = std::fs::read_to_string(root.join(file)).unwrap();
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(text.contains(&sentence), "{file} must say {sentence:?}");
    }
}

#[test]
fn hosted_and_local_core_offers_obey_the_byte_budget_and_ignore_task_routing() {
    for (overlay, hosted) in [
        ("[assistance]\nlean_local=false", false),
        ("[assistance]\nlean_local=true", false),
        (HOSTED, true),
    ] {
        with_agent(overlay, |agent| {
            assert_eq!(agent.hosted_route(), hosted);
            let budget = if hosted {
                Agent::HOSTED_CORE_SCHEMA_BYTES
            } else {
                Agent::CORE_SCHEMA_BYTES
            };
            assert_eq!(agent.core_schema_budget(), budget);
            let offered = agent.offered();
            let schemas = agent.schemas(&offered).unwrap();
            let bytes = serde_json::to_vec(&schemas).unwrap().len();
            let pair = agent
                .schemas(&["task".to_owned(), "message".to_owned()])
                .unwrap();
            eprintln!(
                "delegation pair task+message: {} schema bytes",
                serde_json::to_vec(&pair).unwrap().len()
            );
            eprintln!(
                "core ({overlay:?}): {} tools, {bytes} schema bytes: {offered:?}",
                offered.len()
            );
            assert!(bytes <= budget, "{bytes}: {offered:?}");
            assert!(
                !offered
                    .iter()
                    .any(|name| matches!(name.as_str(), "git" | "working_state")
                        || name.starts_with("mcp__"))
            );
            // A runnable `eval` is core on hosted routes; local budgets admit it only if it fits.
            if hosted {
                assert_eq!(
                    offered.iter().any(|name| name == "eval"),
                    agent.automatic_eval_ready(),
                    "{offered:?}"
                );
            }
            // Delegation is a hosted-route default; job control joins wherever it fits.
            for delegation in ["task", "message"] {
                assert_eq!(
                    offered.iter().any(|name| name == delegation),
                    hosted,
                    "{offered:?}"
                );
            }
            if hosted {
                assert!(offered.iter().any(|name| name == "bg"), "{offered:?}");
            }
            let system = agent.system_messages();
            for query in [
                "Search documentation with Context7",
                "Inspect the browser screenshot",
                "Run a complex audit using task and git",
            ] {
                agent.begin_tool_routing(query);
                agent.rebuild_system();
                assert_eq!(agent.offered(), offered);
                assert_eq!(agent.schemas(&offered).unwrap(), schemas);
                assert_eq!(agent.system_messages(), system);
            }
        });
    }
}

#[test]
fn coding_core_keeps_the_edit_loop_and_defers_loadable_helpers() {
    with_agent(
        &format!("{HOSTED}\n[assistance]\ncoding_core=true\n[ask]\nenabled=true"),
        |agent| {
            for unattended in [false, true] {
                agent.modes.launch.unattended = unattended;
                let offered = agent.offered_with_eval_readiness(false, || true);
                for tool in [
                    "tool_search",
                    "read",
                    "grep",
                    "edit",
                    "write",
                    "bash",
                    "verify",
                ] {
                    assert!(
                        offered.iter().any(|name| name == tool),
                        "{tool}: {offered:?}"
                    );
                }
                for tool in ["ask", "finish"] {
                    assert_eq!(offered.iter().any(|name| name == tool), !unattended);
                }
                for tool in ["task", "message", "todo", "eval", "glob", "find", "bg"] {
                    assert!(!offered.iter().any(|name| name == tool), "{offered:?}");
                }
                let bytes = serde_json::to_vec(&agent.schemas(&offered).unwrap())
                    .unwrap()
                    .len();
                assert!(bytes <= agent.core_schema_budget(), "{bytes}: {offered:?}");
            }
            agent.modes.launch.unattended = false;
            agent.select_tools(&["glob".into()], &[]).unwrap();
            assert!(agent.offered().iter().any(|name| name == "glob"));
            agent.select_tools(&[], &["glob".into()]).unwrap();
            assert!(!agent.offered().iter().any(|name| name == "glob"));
            // Without discovery, keep the sole allowed action callable. Interactive
            // launches also retain the finish control, just as in the unrestricted offer.
            agent.modes.launch.tools = Some(["glob".to_owned()].into());
            assert_eq!(agent.offered(), ["finish", "glob"]);
            agent.modes.launch.unattended = true;
            assert_eq!(agent.offered(), ["glob"]);
        },
    );
}

/// Exercise both runtime states independently of the host's installed interpreters.
#[test]
fn unattended_hosted_runs_offer_eval_when_ready_under_lean_budget() {
    with_agent(HOSTED, |agent| {
        agent.modes.launch.unattended = true;
        for ready in [true, false] {
            let offered = agent.offered_with_eval_readiness(false, || ready);
            assert_eq!(
                offered.iter().any(|name| name == "eval"),
                ready,
                "{offered:?}"
            );
            let schemas = agent.schemas(&offered).unwrap();
            assert!(
                serde_json::to_vec(&schemas).unwrap().len() <= Agent::UNATTENDED_CORE_SCHEMA_BYTES
            );
            if ready {
                let eval = schemas
                    .iter()
                    .find(|s| s["function"]["name"] == "eval")
                    .unwrap();
                let help = eval["function"]["description"].as_str().unwrap();
                for rule in ["real records", "near miss", "independently"] {
                    assert!(help.contains(rule), "{rule}: {help}");
                }
            }
        }
    });
}

/// Hosted print and benchmark runs defer the same long-session helpers as the discovery offer:
/// they cost schema bytes on every request and stay loadable through `tool_search`.
#[test]
fn unattended_hosted_runs_defer_session_helpers_but_keep_them_loadable() {
    with_agent(HOSTED, |agent| {
        let attended = agent.offered();
        agent.modes.launch.unattended = true;
        let offered = agent.offered();
        let discoverable = agent.discoverable_tools(&offered);
        for deferred in [
            "bg", "todo", "verify", "finish", "task", "message", "find", "glob", "grep",
        ] {
            assert!(!offered.iter().any(|name| name == deferred), "{offered:?}");
        }
        for loadable in [
            "bg", "todo", "verify", "finish", "task", "find", "glob", "grep",
        ] {
            assert!(
                discoverable.iter().any(|(name, _)| name == loadable),
                "{loadable}: {discoverable:?}"
            );
        }
        for core in ["read", "edit", "write", "bash", "tool_search"] {
            assert!(offered.iter().any(|name| name == core), "{offered:?}");
        }
        assert!(agent.bg_loadable());
        let bytes = |names: &[String]| {
            serde_json::to_vec(&agent.schemas(names).unwrap())
                .unwrap()
                .len()
        };
        let (before, after) = (bytes(&attended), bytes(&offered));
        eprintln!("hosted unattended tool schemas: {before} -> {after} bytes");
        assert!(after < before);
    });
}

#[test]
fn efficient_unattended_offer_only_shortens_file_help() {
    with_agent(
        &format!("{HOSTED}\n[efficiency]\nenabled=true\ncompact_requests=false"),
        |agent| {
            agent.modes.launch.unattended = true;
            let names = agent.offered();
            let mut normal = agent.full_schemas(&names).unwrap();
            bare_schemas_for(
                &mut normal,
                agent.config,
                &agent.ext,
                true,
                Some(&agent.enabled_tools),
            );
            let mut lean = agent.schemas(&names).unwrap();
            for offer in [&mut normal, &mut lean] {
                crate::agent::run::public_tools::project(offer);
            }
            let saved = serde_json::to_vec(&normal).unwrap().len()
                - serde_json::to_vec(&lean).unwrap().len();
            eprintln!("saved {saved} bytes");
            assert!(saved > 400);
            let edit_desc = lean
                .iter()
                .find(|s| s["function"]["name"] == "edit")
                .and_then(|s| s["function"]["description"].as_str())
                .unwrap();
            assert!(edit_desc.contains("[src/main.rs#3FA9]\nPUT 4.=4:\n+    let total = a + b;"));
            for schema in normal.iter_mut().chain(&mut lean) {
                if matches!(schema["function"]["name"].as_str(), Some("read" | "edit")) {
                    schema["function"]["description"] = Value::Null;
                }
            }
            assert_eq!(normal, lean);
        },
    );
}

#[test]
fn fixed_prefix_budget_ratchet_and_inventory() {
    with_agent(&format!("{HOSTED}\n[efficiency]\nenabled=true"), |agent| {
        agent.modes.launch.unattended = true;
        // The interactive fixture cached its prompt before the launch mode changed.
        agent.rebuild_system();
        let names = agent.offered();
        let mut schemas = agent.schemas(&names).unwrap();
        crate::agent::run::public_tools::project(&mut schemas);

        let mut total_schema = 0usize;
        let mut desc_total = 0usize;
        for schema in &schemas {
            let name = schema["function"]["name"].as_str().unwrap_or("?");
            let full = serde_json::to_vec(schema).unwrap().len();
            let desc = schema["function"]["description"]
                .as_str()
                .map_or(0, str::len);
            total_schema += full;
            desc_total += desc;
            eprintln!(
                "schema {name:12}: total={full:4}B desc={desc:4}B params={}B",
                full - desc
            );
            eprintln!(
                "  params_json: {}",
                serde_json::to_string(&schema["function"]["parameters"]).unwrap()
            );
        }
        let array_bytes = serde_json::to_vec(&schemas).unwrap().len();

        let system_msgs = agent.system_messages();
        let system: String = system_msgs
            .iter()
            .filter_map(|m| m["content"].as_str())
            .collect::<Vec<_>>()
            .join("\n");
        let system_bytes = system.len();
        eprintln!(
            "system total: {system_bytes}B ({} messages)",
            system_msgs.len()
        );
        for section in system.split("\n\n# ") {
            let heading = section.lines().next().unwrap_or("(top)");
            let short = &heading[..heading.len().min(32)];
            eprintln!("system section {short:32}: {:4}B", section.len());
        }
        if let Some(env_sec) = system
            .split("\n\n# ")
            .find(|s| s.starts_with("Environment"))
        {
            eprintln!("--- ENV FULL ({}B) ---\n{env_sec}", env_sec.len());
        }
        let total_fixed = system_bytes + array_bytes;
        eprintln!(
            "FIXED PREFIX TOTAL: system={system_bytes}B + schemas={array_bytes}B (desc={desc_total}B, raw_sum={total_schema}B) = {total_fixed}B (~{} tok/req, ~{} tok / 30 req)",
            total_fixed / 4,
            total_fixed * 30 / 4
        );
        // Hard ratchet: prevents silent fixed-prefix regressions on hosted unattended runs.
        assert!(
            array_bytes <= 9_050,
            "hosted unattended tool_schema_bytes regressed: {array_bytes}B > 9050B"
        );
        assert!(
            system_bytes <= 8_800,
            "hosted unattended system_bytes regressed: {system_bytes}B > 8800B"
        );
        // Verify full argument explanations remain recoverable on error via `parameter_help`.
        let shell_help = agent.parameter_help("bash").unwrap();
        for param in [
            "idle_timeout",
            "pty",
            "expected_exit_codes",
            "output",
            "timeout",
            "command",
        ] {
            assert!(
                shell_help.contains(param),
                "parameter_help(bash) missing {param}: {shell_help}"
            );
        }
        // Verification-critical parameter descriptions stay inline in the offered schema.
        let shell_props = schemas
            .iter()
            .find(|s| s["function"]["name"] == "shell")
            .unwrap()["function"]["parameters"]["properties"]
            .as_object()
            .unwrap();
        assert!(shell_props["check"]["description"].is_string());
        assert!(shell_props["check_paths"]["description"].is_string());
    });
}

#[test]
fn projected_unattended_schema_cost() {
    with_agent(HOSTED, |agent| {
        agent.modes.launch.unattended = true;
        for jobs in [false, true] {
            let mut names = agent.offered();
            if jobs {
                names.push("bg".into());
            }
            let mut schemas = agent.schemas(&names).unwrap();
            crate::agent::run::public_tools::project_with(
                &mut schemas,
                |route| crate::agent::run::public_tools::route_eligible(agent, route),
                Some(&agent.ext),
            );
            let bytes = serde_json::to_vec(&schemas).unwrap().len();
            let description = |name: &str| {
                schemas
                    .iter()
                    .find(|s| s["function"]["name"] == name)
                    .unwrap()["function"]["description"]
                    .as_str()
                    .unwrap()
            };
            let prose: usize = schemas
                .iter()
                .map(|s| s["function"]["description"].as_str().unwrap().len())
                .sum();
            eprintln!("jobs={jobs} projected bytes={bytes} descriptions={prose}");
            for grammar in [
                "[PATH#TAG]",
                "PUT N.=M:",
                "CUT N.=M",
                "PUT >N*:",
                "@tmp",
                "conflict",
            ] {
                assert!(description("edit").contains(grammar), "missing {grammar}");
            }
            assert!(description("edit").len() <= 1150);
            assert!(description("tools").contains("load:true"));
            assert!(description("tools").len() <= 230);
            assert!(schemas.iter().all(|s| {
                !s["function"]["description"]
                    .as_str()
                    .unwrap()
                    .starts_with("Select a listed action. ")
            }));
            if jobs {
                let guide = description("jobs");
                assert!(
                    guide.contains("persist=true")
                        && guide.contains("without ready")
                        && guide.contains("wait until="),
                    "{guide}"
                );
            }
        }
    });
}

#[test]
fn a_specialist_joins_only_after_an_explicit_load_and_preserves_the_system_band() {
    with_agent("[assistance]\nlean_local=false", |agent| {
        let before = agent.offered();
        let system = agent.system_messages();
        let output = load_tools(agent, json!({"names":["git"]}));
        assert!(!output.is_error, "{}", output.text);
        let after = agent.offered();
        assert!(after.contains(&"git".to_owned()));
        assert!(before.iter().all(|name| after.contains(name)));
        assert_eq!(
            agent.system_messages(),
            system,
            "loading changes schemas, not cached policy"
        );
        let output = load_tools(agent, json!({"unload":["git"]}));
        assert!(!output.is_error, "{}", output.text);
        assert_eq!(agent.offered(), before);
    });
}

#[test]
fn searching_a_specialist_leaves_the_offer_and_cached_prefix_unchanged() {
    with_agent("", |agent| {
        struct Quiet;
        impl Ui for Quiet {}
        let before = agent.offered();
        let system = agent.system_messages();
        let mut backend = agent.backend.take().unwrap();
        let result = agent.dispatch(
            &mut backend,
            &ToolCall {
                id: "search".into(),
                name: "tool_search".into(),
                arguments: json!({"query":"git"}),
                malformed_arguments: false,
            },
            &mut Quiet,
        );
        agent.backend = Some(backend);
        assert!(!result.is_error, "{}", result.text);
        let entries: Value = serde_json::from_str(&result.text).unwrap();
        assert!(
            entries
                .as_array()
                .unwrap()
                .iter()
                .any(|entry| entry["name"] == "git.native"
                    && entry["status"] == "not_loaded"
                    && entry["next"].as_str().unwrap().contains("action:load"))
        );
        assert_eq!(agent.offered(), before);
        assert_eq!(agent.system_messages(), system);
        assert!(agent.discovered_tools().is_empty());
    });
}

#[test]
fn batch_order_exceptions_remain_visible_in_the_offer() {
    with_agent(HOSTED, |agent| {
        let offered = agent.offered();
        let schemas = agent.schemas(&offered).unwrap();
        for (name, exception) in [
            ("bash", "others run in order"),
            ("finish", "last in a batch"),
        ] {
            let schema = schemas
                .iter()
                .find(|schema| schema["function"]["name"] == name)
                .unwrap();
            assert!(
                schema["function"]["description"]
                    .as_str()
                    .unwrap()
                    .contains(exception)
            );
            assert_eq!(*schema, agent.schemas(&[name.to_owned()]).unwrap()[0]);
        }
    });
}

#[test]
fn shell_names_job_controls_as_loadable_only_where_the_core_offer_lacks_them() {
    const LOADER: &str = "`tools` action=load names:[\"bg\"]";
    with_agent(HOSTED, |agent| {
        assert!(!agent.bg_loadable());
        let bash = &agent.schemas(&["bash".into()]).unwrap()[0];
        let text = bash["function"]["description"].as_str().unwrap();
        assert!(!text.contains(LOADER), "{text}");
        // Hosted routes keep the tools' own texts: dialect, output format, sandbox.
        let grep = &agent.schemas(&["grep".into()]).unwrap()[0];
        assert!(
            grep["function"]["description"]
                .as_str()
                .unwrap()
                .starts_with("grep: search file contents with a Rust regex")
        );
        assert!(text.contains("$TMPDIR") || cfg!(windows), "{text}");
    });
    with_agent("[assistance]\nlean_local=true", |agent| {
        assert!(!agent.offered().iter().any(|name| name == "bg"));
        assert!(agent.bg_loadable());
        let bash = &agent.schemas(&["bash".into()]).unwrap()[0];
        let text = bash["function"]["description"].as_str().unwrap();
        assert!(text.contains(LOADER), "{text}");
        let operations = agent.selection_owners(&["bg".into()]).unwrap();
        agent.select_tools(&operations, &[]).unwrap();
        assert!(agent.offered().iter().any(|name| name == "bg"));
        let refreshed = &agent.schemas(&["bash".into()]).unwrap()[0];
        assert!(
            !refreshed["function"]["description"]
                .as_str()
                .unwrap()
                .contains(LOADER)
        );
        // The shorter local texts keep the facts a first call depends on.
        assert!(text.contains("$TMPDIR") || cfg!(windows), "{text}");
        assert!(!text.contains("automatically"), "{text}");
        let grep = &agent.schemas(&["grep".into()]).unwrap()[0];
        let grep = grep["function"]["description"].as_str().unwrap();
        for fact in [
            "Rust regex",
            "lookaround",
            "path:line:text",
            "`;`-separated",
            "next_cursor",
        ] {
            assert!(grep.contains(fact), "{fact}: {grep}");
        }
        let glob = &agent.schemas(&["glob".into()]).unwrap()[0];
        assert!(
            glob["function"]["description"]
                .as_str()
                .unwrap()
                .contains("next_cursor")
        );
    });
}

#[test]
fn a_background_job_loads_bg_through_the_selection_owner_in_the_stable_offer() {
    with_agent("[assistance]\nlean_local=true", |agent| {
        assert!(agent.stable_tool_offer());
        let system = agent.system_messages();
        assert!(agent.load_bg_for_background_job());
        assert!(agent.offered().iter().any(|name| name == "bg"));
        assert!(agent.enabled_tools.contains("bg"));
        assert!(!agent.bg_loadable());
        assert!(!agent.load_bg_for_background_job(), "loads once");
        assert_eq!(agent.system_messages(), system);
    });
}

fn search(agent: &mut Agent<'_>, arguments: Value) -> ToolOutput {
    struct Quiet;
    impl Ui for Quiet {}
    let mut backend = agent.backend.take().unwrap();
    let result = agent.dispatch(
        &mut backend,
        &ToolCall {
            id: "search".into(),
            name: "tool_search".into(),
            arguments,
            malformed_arguments: false,
        },
        &mut Quiet,
    );
    agent.backend = Some(backend);
    result
}

#[test]
fn tool_search_with_load_selects_the_match_in_one_step() {
    with_agent("", |agent| {
        let before = agent.offered();
        assert!(!before.iter().any(|name| name == "git"));
        let result = search(agent, json!({"query":"git","load":true}));
        assert!(!result.is_error, "{}", result.text);
        let entries: Value = serde_json::from_str(&result.text).unwrap();
        let git = entries
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["name"] == "git.native")
            .unwrap();
        assert_eq!(git["status"], "loaded_next_request", "{git}");
        assert!(
            git["parameters"].as_str().unwrap().contains("action*:"),
            "{git}"
        );
        let after = agent.offered();
        assert!(after.contains(&"git".to_owned()));
        assert!(agent.enabled_tools.contains("git"));
        assert!(before.iter().all(|name| after.contains(name)));
    });
}

#[test]
fn select_queries_name_exact_tools_and_report_unknown_ones() {
    with_agent("", |agent| {
        let result = search(agent, json!({"query":"select:lsp, nonexistent"}));
        assert!(!result.is_error, "{}", result.text);
        let entries: Value = serde_json::from_str(&result.text).unwrap();
        let entries = entries.as_array().unwrap();
        assert_eq!(entries.len(), 2, "{entries:?}");
        assert_eq!(entries[0]["name"], "code_intel.language_server");
        assert_eq!(entries[0]["status"], "not_loaded");
        assert_eq!(entries[1]["name"], "nonexistent");
        assert_eq!(entries[1]["status"], "unavailable");
        assert!(!agent.offered().iter().any(|name| name == "lsp"));
        let loaded = search(agent, json!({"query":"select:lsp","load":true}));
        assert!(!loaded.is_error, "{}", loaded.text);
        assert!(agent.offered().iter().any(|name| name == "lsp"));
        assert!(search(agent, json!({"query":"select:"})).is_error);
    });
}

#[test]
fn tool_search_load_is_an_additive_contract_property() {
    with_agent("", |agent| {
        let current = agent.full_schemas(&["tool_search".into()]).unwrap();
        let mut before = current[0].clone();
        before["function"]["parameters"]["properties"]
            .as_object_mut()
            .unwrap()
            .remove("load");
        let registry = crate::tools::integrations::ext::Registry::new();
        let old = crate::tools::surface::contracts::identities(&[before], &registry)["tool_search"]
            .clone();
        assert_ne!(
            old,
            crate::tools::surface::contracts::identities(&current, &registry)["tool_search"]
        );
        let history = vec![json!({"role":"assistant","dial_tool_contracts":{"id":old}})];
        crate::tools::surface::contracts::validate_history(&history, &current, &registry).unwrap();
    });
}

#[test]
fn core_tools_keep_short_parameter_descriptions_and_specialists_stay_bare() {
    with_agent(
        &format!("{HOSTED}\n[efficiency]\ncompact_requests=false"),
        |agent| {
            let schemas = agent
                .schemas(&[
                    "bash".into(),
                    "grep".into(),
                    "bg".into(),
                    "write".into(),
                    "git".into(),
                ])
                .unwrap();
            let property = |tool: usize, name: &str| {
                schemas[tool]["function"]["parameters"]["properties"][name]["description"]
                    .as_str()
                    .map(str::to_owned)
            };
            assert_eq!(property(0, "timeout"), None);
            assert!(
                agent
                    .parameter_help("bash")
                    .is_some_and(|help| help.contains("Seconds before kill (default 300)"))
            );
            assert_eq!(
                property(1, "limit").as_deref(),
                Some("Most matching lines (default 400; otherwise at most 20 per file)")
            );
            assert!(property(2, "lifetime").is_some());
            for schema in schemas.iter().take(3) {
                for (name, value) in schema["function"]["parameters"]["properties"]
                    .as_object()
                    .unwrap()
                {
                    if let Some(text) = value["description"].as_str() {
                        assert!(text.split_whitespace().count() <= 15, "{name}: {text}");
                    }
                    // Nested explanations stay out of the offer.
                    assert!(value["properties"].as_object().is_none_or(|nested| {
                        nested
                            .values()
                            .all(|child| child.get("description").is_none())
                    }));
                }
            }
            // Option compatibility rules survive compaction, so a first call can get them right.
            let persist = property(2, "persist").unwrap();
            for rule in ["pass true on every call", "no pty/stdin/ready"] {
                assert!(persist.contains(rule), "{persist}");
            }
            let ready = property(2, "ready").unwrap();
            for rule in ["log regex", "host needs port", "both must hold"] {
                assert!(ready.contains(rule), "{ready}");
            }
            assert!(property(4, "action").is_none());
        },
    );
}

#[test]
fn parameter_summaries_mark_required_parameters_and_bound_enums() {
    let schema = json!({"function":{"parameters":{"type":"object","required":["action"],"properties":{
        "action":{"type":"string","enum":["a","b","c","d","e","f","g","h","i","j","k","l","m"]},
        "path":{"type":"string"},
    }}}});
    assert_eq!(
        super::parameter_summary(&schema),
        "action*: a|b|c|d|e|f|g|h|i|j|k|l|…; path: string"
    );
}

#[test]
fn stable_offer_surfaces_loadable_tools_without_churning_the_prefix_on_load() {
    with_agent(HOSTED, |agent| {
        assert!(agent.stable_tool_offer());
        let before = agent.system_messages();
        let prompt = serde_json::to_string(&before).unwrap();
        assert!(prompt.contains("Loadable tools (not in schema)"));
        let line = prompt.split("Names: ").nth(1).unwrap();
        let names = super::default_offer_tests::listed_names(line.split("\\n").next().unwrap());
        for specialist in [
            "git.native",
            "code_intel.language_server",
            "edit.structural",
        ] {
            assert!(
                names.iter().any(|name| name == specialist),
                "missing loadable {specialist}: {names:?}"
            );
        }
        let loaded = load_tools(agent, json!({"names":["lsp"]}));
        assert!(!loaded.is_error, "loading lsp failed");
        assert!(agent.offered().iter().any(|name| name == "lsp"));
        assert!(
            agent.system_messages() == before,
            "loading a specialist must not churn the cached system prefix"
        );
    });
}

#[test]
fn stable_offer_auto_offers_git_for_single_and_multi_repo_workspaces() {
    for subrepo in [false, true] {
        with_agent(HOSTED, |agent| {
            let git_dir = if subrepo {
                let child = agent.workspace.root().join("service-a");
                std::fs::create_dir(&child).unwrap();
                child.join(".git")
            } else {
                agent.workspace.root().join(".git")
            };
            std::fs::create_dir(&git_dir).unwrap();
            agent.rebuild_system();
            let offered = agent.offered();
            let mut expected_offer = offered.clone();
            for required in ["git", "task", "message", "bg"] {
                if !expected_offer.iter().any(|name| name == required) {
                    expected_offer.push(required.to_owned());
                }
            }
            let required_bytes = serde_json::to_vec(&agent.schemas(&expected_offer).unwrap())
                .unwrap()
                .len();
            assert!(
                required_bytes <= Agent::HOSTED_CORE_SCHEMA_BYTES,
                "subrepo={subrepo}: required offer needs {required_bytes} bytes (budget {})",
                Agent::HOSTED_CORE_SCHEMA_BYTES
            );
            for expected in ["git", "task", "message", "bg"] {
                assert!(
                    offered.iter().any(|name| name == expected),
                    "subrepo={subrepo} missing {expected}: {offered:?}"
                );
            }
        });
    }
}
