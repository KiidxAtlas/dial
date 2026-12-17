use super::super::{decode, project};
use crate::agent::workers::{live_tasks, subagents};
use crate::config::types::Config;
use crate::llm::ToolCall;
use serde_json::{Value, json};

fn call(arguments: Value) -> ToolCall {
    ToolCall {
        id: "agent-call".into(),
        name: "agent".into(),
        arguments,
        malformed_arguments: false,
    }
}

#[test]
fn single_start_agrees_on_discovered_offered_and_owner_contracts() {
    use super::super::{encode, parameters, route_schema, routes, verify_native_offer};
    use crate::runtime::schema::validate;

    let config = Config::default();
    let native = subagents::schema(&config);
    let route = routes()
        .find(|r| (r.public, r.action) == ("agent", "start"))
        .unwrap();
    let discovered = route_schema(&native, route, &Default::default());
    let mut wire = vec![native.clone()];
    project(&mut wire);
    let assignment = json!({"action":"start","role":"worker","task":"Expose a parser result","scope":"Only parser.rs","deliverable":"One targeted check receipt"});
    let mut cases = vec![
        (assignment.clone(), true),
        (
            json!({"action":"start","tasks":[{"role":"scout","task":"Inspect parser.rs","solution_space":"Read only"}]}),
            true,
        ),
    ];
    for key in ["role", "task", "scope", "deliverable"] {
        let mut missing = assignment.clone();
        missing.as_object_mut().unwrap().remove(key);
        cases.push((missing, false));
        let mut blank = assignment.clone();
        blank[key] = json!("  ");
        cases.push((blank, false));
    }
    let mut mixed = assignment.clone();
    mixed["tasks"] = cases[1].0["tasks"].clone();
    cases.push((mixed, false));
    for (arguments, accepted) in cases {
        assert_eq!(
            validate(parameters(&discovered), &arguments).is_ok(),
            accepted,
            "discovery: {arguments}"
        );
        assert_eq!(
            validate(parameters(&wire[0]), &arguments).is_ok(),
            accepted,
            "wire: {arguments}"
        );
        let mut sent = call(arguments.clone());
        assert_eq!(
            decode(&mut sent, &wire).is_ok(),
            accepted,
            "decode: {arguments}"
        );
        if !accepted {
            assert_eq!(sent.arguments, arguments);
            continue;
        }
        verify_native_offer(&sent, &wire).unwrap();
        validate(parameters(&native), &sent.arguments).unwrap();
        let request = subagents::parse(&sent.arguments, &config).unwrap();
        if arguments == assignment {
            assert!(subagents::launches_worker(&sent.arguments));
            assert_eq!(request.jobs[0].solution_space, "Only parser.rs");
            assert!(
                request.jobs[0]
                    .brief()
                    .contains("One targeted check receipt")
            );
        }
        encode(&mut sent);
        assert_eq!(sent.name, "agent");
        assert_eq!(sent.arguments, arguments);
    }
    let mut legacy = call(
        json!({"action":"start","agent":"worker","task":"Expose a parser result","solution_space":"Only parser.rs"}),
    );
    legacy.name = "task".into();
    decode(&mut legacy, &wire).unwrap();
    verify_native_offer(&legacy, &wire).unwrap();
    assert!(subagents::parse(&legacy.arguments, &config).is_ok());
    encode(&mut legacy);
    assert_eq!(legacy.name, "task");
    assert!(legacy.arguments.get("deliverable").is_none());
}

#[test]
fn run_refusal_explains_assignment_fields_without_offering_withheld_start() {
    use super::super::project_with;

    for offer_start in [true, false] {
        let mut tools = vec![subagents::schema(&Config::default())];
        project_with(
            &mut tools,
            |route| route.action != "start" || offer_start,
            None,
        );
        for field in ["deliverable", "scope"] {
            let mut args = json!({"action":"run","task":"Inspect parser"});
            args[field] = json!("Parser evidence");
            let mut request = call(args.clone());
            let error = decode(&mut request, &tools).unwrap_err();
            assert!(error.contains("solution_space"), "{error}");
            assert_eq!(error.contains("agent.start"), offer_start, "{error}");
            assert_eq!(request.arguments, args);
        }
    }
}

#[test]
fn projected_worker_offer_cannot_reach_parent_controls() {
    let config = Config::default();
    let mut tools = vec![
        subagents::nested_schema(&config),
        live_tasks::message_schema(false),
    ];
    project(&mut tools);
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0]["function"]["name"], "agent");
    for action in ["start", "status", "question", "peer_send"] {
        assert!(
            decode(&mut call(json!({"action":action})), &tools).is_err(),
            "{action}"
        );
    }
    for progress in [None, Some(false), Some(true)] {
        let mut args = json!({"to":"parent","text":"ready"});
        if let Some(progress) = progress {
            args["progress"] = json!(progress);
        }
        let mut message = call(args.clone());
        message.arguments["action"] = json!("message");
        decode(&mut message, &tools).unwrap();
        assert_eq!(message.name, "message");
        assert_eq!(message.arguments, args);
    }
}

#[test]
fn grouped_roles_reach_the_native_writer_policy_without_alias_shadowing() {
    let config = Config::default();
    let mut tools = vec![subagents::schema(&config)];
    project(&mut tools);
    for (args, should_approve) in [
        (
            json!({"role":"scout","task":"Read a file","solution_space":"read only"}),
            false,
        ),
        (
            json!({"role":"worker","task":"Implement parser","solution_space":"parser only"}),
            true,
        ),
        (
            json!({"tasks":[{"role":"worker","task":"Implement parser","solution_space":"parser only"}]}),
            true,
        ),
    ] {
        let mut request = call(args);
        request.arguments["action"] = json!("run");
        decode(&mut request, &tools).unwrap();
        assert_eq!(request.name, "task");
        assert_eq!(
            subagents::launches_worker(&request.arguments),
            should_approve
        );
    }
    for args in [
        json!({"role":"scout","agent":"worker"}),
        json!({"tasks":[{"role":"scout","agent":"worker","task":"Implement parser","solution_space":"parser only"}]}),
    ] {
        let mut request = call(args);
        request.arguments["action"] = json!("run");
        assert!(decode(&mut request, &tools).is_err());
    }
}

#[test]
fn optional_solve_and_consult_retain_independent_opt_in_and_mode_gates() {
    use super::super::{project_with, route_eligible};
    use crate::agent::run::tool_exposure::default_offer_tests::with_default_agent;

    for (solve, consult) in [(false, false), (true, false), (false, true)] {
        with_default_agent(
            &format!("[solve]\nenabled={solve}\n[escalation]\nenabled={consult}"),
            |agent| {
                for plan_mode in [false, true] {
                    agent.plan_mode = plan_mode;
                    let mut schemas = agent
                        .schemas(&["task".into(), "solve".into(), "escalate".into()])
                        .unwrap();
                    project_with(
                        &mut schemas,
                        |route| route_eligible(agent, route),
                        Some(&agent.ext),
                    );
                    assert!(decode(&mut call(json!({"action":"status"})), &schemas).is_ok());
                    for (action, owner, args, enabled) in [
                        (
                            "solve",
                            "solve",
                            json!({"goal":"Check parser","allowed_paths":["parser.rs"],"candidates":["Inspect boundary"],"checks":[{"command":"cargo test"}]}),
                            solve,
                        ),
                        (
                            "consult",
                            "escalate",
                            json!({"goal":"Check parser","question":"What is missing?","evidence":[],"rejected_hypotheses":[]}),
                            consult,
                        ),
                    ] {
                        let mut request = call(args.clone());
                        request.name = format!("agent.{action}");
                        let accepted = decode(&mut request, &schemas);
                        assert_eq!(
                            accepted.is_ok(),
                            enabled && !plan_mode,
                            "{action}: {accepted:?}"
                        );
                        if accepted.is_ok() {
                            assert_eq!(request.name, owner);
                            assert_eq!(request.arguments, args);
                            assert!(crate::agent::safety::approval::needs_approval(
                                &agent.ext, &request
                            ));
                        }
                    }
                }
            },
        );
    }
}
