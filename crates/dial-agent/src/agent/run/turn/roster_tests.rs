//! Checks the tool roster actually offered for each request.
//! A catalog classification is not a promise that all families are callable on every request.
use super::completion_tests::{completion_requests, connect, response};
use super::lifecycle_tests::offers_action;
use super::*;
use crate::agent::run::tool_exposure::default_offer_tests::with_default_agent;
use crate::tools::integrations::ext::{Tool, ToolContext};
use crate::tools::surface::catalog::Origin;
use std::collections::BTreeSet;

// Deliberately independent of runtime selectors, facade groups, and integration declarations.
const CORE: [&str; 17] = [
    "agent", "plan", "ask", "search", "read", "memory", "skill", "write", "edit", "verify",
    "shell", "jobs", "eval", "git", "computer", "mcp", "tools",
];
const OPTIONAL: [&str; 9] = [
    "code_intel",
    "debugger",
    "browser",
    "web_search",
    "ssh",
    "image_generate",
    "image_weights",
    "model_weights",
    "speech",
];
const FIXTURE_CONFIG: &str = r#"
[image]
auto=false
[eval]
auto_offer=false
[codebase]
synthesize_architecture=false
[verification.review]
enabled=false
[compaction]
enabled=false
"#;

struct ExtensionProbe;

impl Tool for ExtensionProbe {
    fn name(&self) -> &str {
        "roster_extension_probe"
    }

    fn schema(&self) -> Value {
        json!({"type":"function","function":{"name":self.name(),"description":"Local fixture","parameters":{"type":"object","properties":{}}}})
    }

    fn needs_approval(&self, _: &Value) -> bool {
        true
    }

    fn call(&self, _: &ToolContext, _: &Value) -> crate::runtime::tool_output::ToolOutput {
        panic!("offering an extension must not execute it")
    }
}

fn foreign(agent: &Agent<'_>, owner: &str) -> bool {
    matches!(
        agent.ext.origin(owner),
        Some(Origin::Mcp | Origin::Extension)
    ) || agent.config.tools.contains_key(owner)
}

fn names(request: &Value) -> Vec<String> {
    request["tools"]
        .as_array()
        .expect("scripted request must carry tools")
        .iter()
        .map(|schema| {
            schema
                .pointer("/function/name")
                .and_then(Value::as_str)
                .expect("function name must be present in captured schema")
                .to_owned()
        })
        .collect()
}

fn advertised_actions<'a>(
    schemas: impl IntoIterator<Item = &'a Value>,
    families: &BTreeSet<&str>,
) -> BTreeSet<String> {
    let mut actions = BTreeSet::new();
    for schema in schemas {
        let family = schema["function"]["name"].as_str().unwrap();
        if !families.contains(family) {
            continue;
        }
        let params = &schema["function"]["parameters"];
        if let Some(enumerated) = params["properties"]["action"]["enum"].as_array() {
            for action in enumerated {
                actions.insert(format!("{family}.{}", action.as_str().unwrap()));
            }
        }
    }
    actions
}

fn capture(agent: &mut Agent<'_>) -> Value {
    let mut scripts = vec![response("The probe is complete.", None)];
    // Interactive OpenAI-compatible fixtures probe slots after the first request; sealed
    // evaluation intentionally avoids this auxiliary request.
    if !agent.hermetic {
        scripts.push(llm::fake::json(200, &json!({"total_slots":1})));
    }
    let server = llm::fake::serve(scripts);
    connect(agent, &server.url);
    let report = agent
        .turn(
            "Briefly say that this probe is complete.",
            &mut crate::agent::NullUi,
        )
        .unwrap();
    assert_eq!(report.text, "The probe is complete.");
    let mut requests = completion_requests(&server);
    assert_eq!(requests.len(), 1, "expected one scripted generation");
    let request = requests.pop().unwrap();
    let names = names(&request);
    assert_eq!(
        names.len(),
        names.iter().collect::<BTreeSet<_>>().len(),
        "duplicate provider functions: {names:?}"
    );
    request
}

fn check_surface(
    failures: &mut Vec<String>,
    case: &str,
    surface: &str,
    observed: BTreeSet<String>,
    declared: &BTreeSet<&str>,
) -> BTreeSet<String> {
    let extras: Vec<_> = observed
        .iter()
        .filter(|name| !declared.contains(name.as_str()))
        .collect();
    if !extras.is_empty() {
        failures.push(format!(
            "{case} {surface} exposes unexpected native families: {extras:?}"
        ));
    }
    observed
}

#[test]
fn public_roster_conforms_in_catalog_discovery_and_scripted_turns() {
    let declared: BTreeSet<_> = CORE.into_iter().chain(OPTIONAL).collect();
    assert_eq!(declared.len(), 26, "independent roster must be disjoint");
    // Use all legacy integration declarations to exercise lazy native schemas, not to define
    // their permitted public names. Registration does not start optional runtime tools.
    let integrations =
        toml::Value::try_from(crate::config::tools::integrations::INTEGRATION_TOOLS).unwrap();
    let mut seen = BTreeSet::new();
    let mut failures = Vec::new();
    for (case, overlay) in [
        (
            "lean-local",
            format!("{FIXTURE_CONFIG}\n[assistance]\nlean_local=true"),
        ),
        (
            "hosted-profile",
            format!(
                "{FIXTURE_CONFIG}\n[endpoint]\nbase_url='https://dial-roster.invalid/v1'\n[assistance]\nlean_local=false"
            ),
        ),
        (
            "integrations cleared",
            format!("integrations=[]\n{FIXTURE_CONFIG}"),
        ),
        (
            "opted-in integrations",
            format!("integrations={integrations}\n{FIXTURE_CONFIG}"),
        ),
        (
            "context and investigation",
            format!(
                "integrations={integrations}\n{FIXTURE_CONFIG}\nexperimental_context_management=true\n[checkpoint]\nenabled=true"
            ),
        ),
        (
            "experience and specialists",
            format!(
                "{FIXTURE_CONFIG}\n[improve]\nenabled=true\n[solve]\nenabled=true\n[escalation]\nenabled=true"
            ),
        ),
        ("desktop speaker on", FIXTURE_CONFIG.to_owned()),
        ("plan mode", FIXTURE_CONFIG.to_owned()),
        ("goal mode", FIXTURE_CONFIG.to_owned()),
    ] {
        with_default_agent(&overlay, |agent| {
            match case {
                "desktop speaker on" => {
                    agent.set_spoken_replies(Some(Arc::new(std::sync::atomic::AtomicBool::new(
                        true,
                    ))));
                }
                "plan mode" => {
                    agent.set_plan_mode(true);
                    assert!(agent.plan_mode());
                }
                "goal mode" => {
                    agent.modes.goal.interview = true;
                    assert!(agent.modes.goal.tool_offered());
                }
                "hosted-profile" => assert!(agent.hosted_route()),
                "lean-local" => assert!(!agent.hosted_route()),
                "opted-in integrations" => {
                    agent
                        .register_host_tools(vec![Arc::new(ExtensionProbe)])
                        .unwrap();
                    assert_eq!(
                        agent.ext.origin(ExtensionProbe.name()),
                        Some(Origin::Extension)
                    );
                }
                _ => {}
            }
            seen.extend(check_surface(
                &mut failures,
                case,
                "available catalog",
                agent
                    .available_tool_names()
                    .into_iter()
                    .filter(|name| !foreign(agent, name))
                    .collect(),
                &declared,
            ));
            let discovery = agent.public_discovery(false);
            seen.extend(check_surface(
                &mut failures,
                case,
                "tool discovery",
                discovery
                    .iter()
                    .filter_map(|(name, entry)| {
                        if let Some((family, _)) = entry.operation {
                            Some(family.to_owned())
                        } else {
                            (!foreign(agent, &entry.owner)).then_some(name.clone())
                        }
                    })
                    .collect(),
                &declared,
            ));
            let catalog = agent
                .tool_catalog()
                .expect("public catalog schemas must be valid");
            let catalog_actions =
                advertised_actions(catalog.definitions().map(|def| &def.schema), &declared);
            let spoken = case == "desktop speaker on";
            assert_eq!(catalog_actions.contains("speech.speak"), spoken, "{case}");
            assert_eq!(discovery.contains_key("speech.speak"), spoken, "{case}");
            let request = capture(agent);
            assert_eq!(offers_action(&request, "speech", "speak"), spoken, "{case}");
            // Compare exact selectors, not just top-level names. Discovery can legitimately
            // list more operations than the current provider request can call.
            for action in advertised_actions(request["tools"].as_array().unwrap(), &declared) {
                if !catalog_actions.contains(&action) {
                    failures.push(format!(
                        "{case} advertised {action} without matching catalog action"
                    ));
                }
                let family = action.split_once('.').unwrap().0;
                // Native discovery entries describe the entire tool, including its own actions.
                if !discovery
                    .get(&action)
                    .is_some_and(|entry| entry.operation.is_some())
                    && !discovery
                        .get(family)
                        .is_some_and(|entry| entry.operation.is_none())
                {
                    failures.push(format!(
                        "{case} advertised {action} without matching discovery"
                    ));
                }
            }
            let wire = names(&request);
            if let Some(action) = match case {
                "plan mode" => Some("exit_plan"),
                "goal mode" => Some("goal_create"),
                _ => None,
            } && !offers_action(&request, "plan", action)
            {
                failures.push(format!("{case} did not advertise plan.{action}: {wire:?}"));
            }
            if case == "opted-in integrations" {
                assert!(
                    wire.iter().any(|name| name == ExtensionProbe.name()),
                    "{wire:?}"
                );
            }
            assert!(wire.iter().any(|name| name == "read"), "{case}: {wire:?}");
            seen.extend(check_surface(
                &mut failures,
                case,
                "provider schemas",
                wire.into_iter()
                    .filter(|name| !foreign(agent, name))
                    .collect(),
                &declared,
            ));
        });
    }
    let missing: Vec<_> = declared
        .into_iter()
        .filter(|name| !seen.contains(*name))
        .collect();
    if !missing.is_empty() {
        failures.push(format!("declared families never observed: {missing:?}"));
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn sealed_evaluation_keeps_its_separate_native_tool_contract() {
    let root = tempfile::tempdir().unwrap();
    let config = crate::config::types::Config::default();
    let version = crate::config::types::Version {
        id: 0,
        parent: None,
        kind: "config".into(),
        harness: config.harness.clone(),
        adapter: None,
        status: "active".into(),
    };
    let backend = Backend::new(
        crate::llm::provider::ProviderKind::Endpoint {
            base_url: "http://127.0.0.1:9/v1".into(),
            model: "test".into(),
            api_key: None,
        },
        Default::default(),
        5,
    );
    let mut agent = Agent::hermetic(&config, backend, &version, root.path(), None, None).unwrap();
    let observed: BTreeSet<_> = names(&capture(&mut agent)).into_iter().collect();
    assert_eq!(
        observed,
        ["bash", "edit", "glob", "grep", "read", "todo", "write"]
            .map(str::to_owned)
            .into()
    );
}
