use super::*;

fn context<'a>(workspace: &'a crate::tools::Workspace, config: &'a Config) -> ToolContext<'a> {
    ToolContext {
        workspace,
        config,
        mutation_authorizer: None,
        confirm: None,
    }
}

fn settled(outcome: CellOutcome) -> Value {
    match outcome {
        CellOutcome::Value(value) => value,
        CellOutcome::Moved(job, _) => panic!("cell unexpectedly moved to background job {job}"),
    }
}

#[test]
fn eval_callback_files_are_bounded_deduplicated_and_host_reported() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let read = |path: &str| json!({"path": path, "content": "private bytes", "sha256": "digest"});
    let mut files = CallbackFiles::default();
    files.observe(
        root,
        true,
        &[],
        &ToolOutput::structured(read("./input.csv")),
    );
    let batch = ToolOutput::structured(json!([
        {"is_error":false, "data":read("input.csv")},
        {"is_error":false, "data":read("more.csv")},
        {"is_error":true, "data":read("denied.csv")},
        {"is_error":false, "data":read("fake.csv")},
        {"is_error":false, "data":read("../private.csv")}
    ]))
    .with_changes([root.join("out.csv"), root.join("out.csv")]);
    files.observe(root, false, &[0, 1, 2, 4], &batch);
    let mut out = code_output(Ok(json!({"value": 42, "dial_callback_files": "fake"})));
    files.report(&mut out);
    let data = out.data.unwrap();
    let receipt = &data["dial_callback_files"];
    assert_eq!(
        receipt["read"]["examples"],
        json!(["input.csv", "more.csv"])
    );
    assert_eq!(receipt["changed"]["examples"], json!(["out.csv"]));
    assert_eq!(receipt["read"]["count"], 2);
    assert!(!out.text.contains("private bytes"));
    assert_eq!(serde_json::from_str::<Value>(&out.text).unwrap(), data);

    let mut files = CallbackFiles::default();
    for i in 0..70 {
        files.observe(
            root,
            true,
            &[],
            &ToolOutput::structured(read(&format!("f{i:02}"))),
        );
    }
    let mut out = code_output(Err("runtime failed".into()));
    files.report(&mut out);
    assert!(out.is_error && out.text.contains("runtime failed"));
    assert_eq!(
        out.data.unwrap()["dial_callback_files"]["read"],
        json!({
            "count":64, "capped":true, "examples":["f00", "f01", "f02"]
        })
    );

    let mut out = code_output(Ok(json!({"value": 42, "dial_callback_files": "fake"})));
    CallbackFiles::default().report(&mut out);
    assert_eq!(out.data.unwrap(), json!({"value":42}));
}

#[test]
fn whole_read_witnesses_are_private_and_exclude_partial_or_failed_reads() {
    let root = tempfile::tempdir().unwrap();
    let mut files = CallbackFiles::default();
    let sha = "a".repeat(64);
    let read =
        |path: &str| json!({"path":path,"sha256":sha,"content":"x","encoding":"text","bytes":1});
    let mut partial = read("partial");
    partial["offset"] = json!(1);
    files.observe(root.path(), true, &[], &ToolOutput::structured(partial));
    files.observe(
        root.path(),
        false,
        &[0, 1],
        &ToolOutput::structured(json!([
            {"is_error":false,"data":read("saved")}, {"is_error":true,"data":read("denied")}
        ])),
    );
    let mut out = code_output(Ok(json!({"value":1})));
    files.report(&mut out);
    assert_eq!(out.execution.eval_reads.len(), 1);
    assert_eq!(out.execution.eval_reads["saved"], sha);
    assert!(!out.text.contains(&sha));
    assert!(
        !serde_json::to_string(&out.execution)
            .unwrap()
            .contains(&sha)
    );
}

#[cfg(target_os = "macos")]
#[test]
fn python_write_attempts_only_annotate_matching_observed_versions() {
    let dir = tempfile::tempdir().unwrap();
    let ws = unsandboxed(&dir).with_shell_backend(crate::config::types::ShellBackend::System);
    for name in ["path.txt", "file.txt", "peer.txt", "raced.txt"] {
        let path = ws.root().join(name);
        std::fs::write(&path, "old").unwrap();
        ws.store().record(&path, "old", &[(1, 1)]);
    }
    let config = threshold_config(0);
    let tool = EvalTool::new(config.eval.clone(), config.kernel.clone());
    let code = r#"from pathlib import Path
for name in ['path.txt', 'raced.txt']:
    Path(name).write_text('new')
with open('file.txt', 'w') as f:
    f.write('new')
Path('peer.txt').read_text()"#;
    let out = tool.call(
        &context(&ws, &config),
        &json!({"language":"py", "code":code,"background":false}),
    );
    assert!(!out.is_error, "{}", out.text);
    assert!(out.data.unwrap().get("_write_paths").is_none());
    for name in ["peer.txt", "raced.txt"] {
        std::fs::write(ws.root().join(name), "peer").unwrap();
    }
    let mut changes: Vec<_> = ws
        .changed_observations_with_context()
        .into_iter()
        .map(|c| (c.path, c.eval_write_attempt))
        .collect();
    changes.sort();
    assert_eq!(
        changes,
        [
            ("file.txt".into(), true),
            ("path.txt".into(), true),
            ("peer.txt".into(), false),
            ("raced.txt".into(), false)
        ]
    );
    assert!(ws.changed_observations().is_empty());
    assert!(
        ws.store()
            .check_ranges(&ws.root().join("file.txt"), "new", &[(1, 1)])
            .is_err()
    );
}

#[cfg(target_os = "macos")]
#[test]
fn eval_callback_files_are_visible_after_a_running_cell() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = unsandboxed(&dir);
    let config = threshold_config(0);
    let tool = EvalTool::new(config.eval.clone(), config.kernel.clone());
    let ctx = context(&workspace, &config);
    let out = tool.call_with_dispatch(
        &ctx,
        &json!({"language":"js","code":"await tool.read({path:'input.csv',format:'text'}); throw new Error('after read')", "background":false}),
        &|_| {},
        &AtomicBool::new(false),
        &no_background,
        &mut |callback| {
            assert!(matches!(callback, ToolCallback::Call { name, arguments }
                if name == "read" && arguments["path"] == "input.csv"));
            ToolOutput::structured(json!({"path":"input.csv","content":"fixture","sha256":"test"}))
        },
    );
    assert!(
        out.is_error && out.text.contains("after read"),
        "{}",
        out.text
    );
    assert_eq!(
        out.data.unwrap()["dial_callback_files"]["read"]["examples"],
        json!(["input.csv"])
    );
}

#[cfg(target_os = "macos")]
#[test]
fn uncaught_callback_refusal_is_not_an_ordinary_runtime_error() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = unsandboxed(&dir);
    let config = threshold_config(0);
    let tool = EvalTool::new(config.eval.clone(), config.kernel.clone());
    let ctx = context(&workspace, &config);
    for (code, unsupported) in [
        ("await tool.skill({})", true),
        (
            "try { await tool.skill({}) } catch {} throw new Error('later')",
            false,
        ),
    ] {
        let out = tool.call_with_dispatch(
            &ctx,
            &json!({"language":"js","code":code,"background":false}),
            &|_| {},
            &AtomicBool::new(false),
            &no_background,
            &mut |_| ToolOutput::err(callback_unavailable("skill")),
        );
        assert!(out.is_error);
        assert_eq!(
            out.data.unwrap()["error_kind"] == "unsupported_operation",
            unsupported,
            "{}",
            out.text
        );
    }
}

#[test]
fn check_source_digest_obeys_read_admission_and_whole_file_limit() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("data");
    std::fs::write(&file, b"abc").unwrap();
    let ws = Workspace::new(dir.path()).unwrap();
    assert_eq!(
        check_source_digest(&ws, "data").as_deref(),
        Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
    );
    let denied = ws
        .clone()
        .with_policy(crate::tools::exec::sandbox::Policy::Dev {
            deny_read: vec![file.clone()],
            extra_write: vec![],
            allow_network: false,
            serial_ports: false,
        });
    assert_eq!(check_source_digest(&denied, "data"), None);
    let protected = ws.clone().with_protected_paths(std::slice::from_ref(&file));
    assert_eq!(check_source_digest(&protected, "data"), None);
    std::fs::File::options()
        .write(true)
        .open(file)
        .unwrap()
        .set_len(1024 * 1024 + 1)
        .unwrap();
    assert_eq!(check_source_digest(&ws, "data"), None);
}

#[cfg(unix)]
#[test]
fn check_source_digest_does_not_inherit_sensitive_or_attached_roots() {
    let dir = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let protected = outside.path().canonicalize().unwrap();
    std::fs::write(protected.join("private"), b"fixture").unwrap();
    std::os::unix::fs::symlink(&protected, dir.path().join("link")).unwrap();
    let mut ws = Workspace::new(dir.path())
        .unwrap()
        .with_protected_paths(std::slice::from_ref(&protected));
    ws.grant_sensitive_directory(&protected).unwrap();
    assert!(ws.resolve_read("link/private").is_ok());
    assert_eq!(check_source_digest(&ws, "link/private"), None);
    std::fs::write(dir.path().join("ordinary"), b"allowed").unwrap();
    assert!(check_source_digest(&ws, "ordinary").is_some());
}

/// Parses `MAX_FRAME = a * b * ...` from a driver source and returns the product.
fn declared_frame_limit(source: &str, name: &str) -> usize {
    let line = source
        .lines()
        .find(|line| {
            line.trim_start()
                .trim_start_matches("const ")
                .starts_with("MAX_FRAME =")
        })
        .unwrap_or_else(|| panic!("{name} declares no MAX_FRAME"));
    let expr = line.split_once('=').unwrap().1.trim().trim_end_matches(';');
    expr.split('*')
        .map(|factor| {
            factor
                .trim()
                .parse::<usize>()
                .unwrap_or_else(|_| panic!("{name}: unparsable MAX_FRAME factor in {line:?}"))
        })
        .product()
}

#[test]
fn driver_frame_limits_match_the_controller() {
    let controller = crate::runtime::json_transport::MAX_FRAME;
    for (name, source) in [
        ("eval/driver.cjs", include_str!("driver.cjs")),
        ("eval/embedded/shim.js", include_str!("embedded/shim.js")),
        ("kernel/driver.py", include_str!("../kernel/driver.py")),
    ] {
        assert_eq!(
            declared_frame_limit(source, name),
            controller,
            "{name} frame limit drifted"
        );
    }
}

#[test]
fn declared_frame_limit_parses_known_forms() {
    assert_eq!(declared_frame_limit("const MAX_FRAME = 2 * 3;\n", "js"), 6);
    assert_eq!(
        declared_frame_limit("  const MAX_FRAME = 4 * 1024;", "shim"),
        4096
    );
    assert_eq!(declared_frame_limit("MAX_FRAME = 5\n", "py"), 5);
}

#[cfg(target_os = "macos")]
#[test]
fn bundled_node_eval_runs_with_private_dial_storage_protected() {
    if !crate::setup::deps::bundled_node::available()
        || !crate::tools::exec::sandbox::require_for_test()
    {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let user = crate::config::paths::user_dir().unwrap();
    let workspace = Workspace::new(dir.path())
        .unwrap()
        .with_protected_paths(&[user]);
    let config = Config::default();
    let tool = EvalTool::new(config.eval.clone(), config.kernel.clone());
    let ctx = context(&workspace, &config);
    let result = settled(
        run_cell(
            &tool,
            &ctx,
            json!({"language":"js", "code":"40 + 2", "background":false}),
            &|_| Err("no background".into()),
        )
        .unwrap(),
    );
    assert!(result["error"].is_null(), "{result}");
    assert_eq!(result["value"], "42");
}

#[test]
fn bundled_default_node_failure_never_silently_changes_eval_engine() {
    assert_eq!(
        embedded_fallback_available("node"),
        embedded_js_available() && !crate::setup::deps::bundled_node::available()
    );
    // Keep the pre-existing fallback policy for explicit operator overrides.
    assert_eq!(
        embedded_fallback_available("/missing/custom-node"),
        embedded_js_available()
    );
}

/// JavaScript resolves through the embedded engine on unix builds, so these checks observe Python only.
#[cfg(unix)]
fn python_languages(workspace: &std::path::Path, config: &Config) -> Vec<&'static str> {
    installed_languages(workspace, config)
        .into_iter()
        .filter(|language| *language == "py")
        .collect()
}

#[test]
fn eval_schema_and_launchers_show_only_selected_languages() {
    let dir = tempfile::tempdir().unwrap();
    for (mode, py, js) in [
        (EvalLanguage::Python, true, false),
        (EvalLanguage::JavaScript, false, true),
        (EvalLanguage::Both, true, true),
    ] {
        let mut config = Config::default();
        config.eval.default_language = mode;
        let guidance = runtime_guidance(dir.path(), &config);
        let schema = EvalTool::new(config.eval, config.kernel).schema();
        let text = schema.to_string();
        for (name, helper, selected) in [
            ("Python", "expected_sha256", py),
            ("JavaScript", "expectedSha256", js),
        ] {
            assert_eq!(guidance.contains(name), selected, "{guidance}");
            assert_eq!(text.contains(name), selected, "{text}");
            assert_eq!(text.contains(helper), selected, "{text}");
        }
        assert_eq!(text.contains("synchronous"), py);
        assert_eq!(text.contains("Embedded JS"), js);
        assert!(text.contains("Reuse variables and results"));
        assert!(text.contains(NO_SUBPROCESS_GUIDANCE), "{text}");
        // Cells cannot launch utilities, so neither text may recommend them.
        for offered in [&text, &guidance] {
            assert!(!offered.contains("installed utilities"), "{offered}");
        }
    }
}

#[test]
fn eval_default_selects_namespace_and_explicit_language_wins() {
    use crate::config::tools::eval::EvalLanguage;
    use crate::runtime::execution::EvalNamespace;
    let dir = tempfile::tempdir().unwrap();
    let workspace = Workspace::new(dir.path()).unwrap();
    for (setting, expected, other, label) in [
        (
            EvalLanguage::Python,
            EvalNamespace::Python,
            "js",
            "Default: Python",
        ),
        (
            EvalLanguage::JavaScript,
            EvalNamespace::JavaScript,
            "py",
            "Default: JavaScript",
        ),
    ] {
        let mut config = Config::default();
        config.eval.default_language = setting;
        let tool = EvalTool::new(config.eval.clone(), config.kernel.clone());
        let ctx = context(&workspace, &config);
        assert!(
            tool.schema()["function"]["description"]
                .as_str()
                .unwrap()
                .contains(label)
        );
        let reset = tool.call(&ctx, &json!({"action":"reset"}));
        assert_eq!(
            reset.execution.namespace_reset,
            Some(expected),
            "{}",
            reset.text
        );
        let explicit = tool.call(&ctx, &json!({"action":"reset","language":other}));
        let other_namespace = if other == "js" {
            EvalNamespace::JavaScript
        } else {
            EvalNamespace::Python
        };
        assert_eq!(explicit.execution.namespace_reset, Some(other_namespace));
    }
}

#[cfg(target_os = "macos")]
#[test]
fn eval_omitted_language_executes_real_python_or_configured_javascript() {
    let dir = tempfile::tempdir().unwrap();
    // The dev policy permits loading Xcode's Python framework outside system paths.
    let workspace =
        Workspace::new(dir.path())
            .unwrap()
            .with_policy(crate::tools::exec::sandbox::Policy::Dev {
                deny_read: Vec::new(),
                extra_write: Vec::new(),
                allow_network: false,
                serial_ports: false,
            });
    let mut config = Config::default();
    for (setting, code, expected) in [
        (
            config.eval.default_language,
            "import re\nprint(re.findall(r'(x)', 'xx'))",
            "['x', 'x']",
        ),
        (
            crate::config::tools::eval::EvalLanguage::JavaScript,
            "console.log(typeof 42)",
            "number",
        ),
    ] {
        config.eval.default_language = setting;
        let tool = EvalTool::new(config.eval.clone(), config.kernel.clone());
        let out = tool.call(
            &context(&workspace, &config),
            &json!({"code":code,"background":false}),
        );
        assert!(!out.is_error, "{}", out.text);
        assert_eq!(
            out.data.unwrap()["stdout"].as_str().unwrap().trim(),
            expected
        );
    }
}

#[test]
fn control_operations_do_not_start_an_interpreter() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = crate::tools::Workspace::new(dir.path()).unwrap();
    let mut config = Config::default();
    config.eval.node = "/missing-dial-test-node".into();
    config.kernel.python = "/missing-dial-test-python".into();
    let tool = EvalTool::new(config.eval.clone(), config.kernel.clone());
    for action in ["status", "reset", "cancel"] {
        let output = tool.call(&context(&workspace, &config), &json!({"action":action}));
        assert!(!output.is_error, "{action}: {}", output.text);
    }
    for language in ["js", "py"] {
        for action in ["status", "reset", "cancel"] {
            let output = tool.call(
                &context(&workspace, &config),
                &json!({"language":language,"action":action}),
            );
            assert!(!output.is_error, "{language} {action}: {}", output.text);
        }
    }
    assert_eq!(tool.js.cell.pid.load(Ordering::Acquire), 0);
}

#[test]
fn eval_refuses_invalid_or_mismatched_language_before_execution() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = Workspace::new(dir.path()).unwrap();
    let mut config = Config::default();
    config.eval.default_language = EvalLanguage::Both;
    let tool = EvalTool::new(config.eval.clone(), config.kernel.clone());
    for (args, hint) in [
        (json!({"code":"const x = 1"}), "language=js"),
        (json!({"language":null,"code":"1"}), "language"),
        (json!({"language":123,"code":"1"}), "language"),
        (
            json!({"language":"js","code":"import pathlib,json,collections"}),
            "language=py",
        ),
        (
            json!({"language":"js","code":"# note\nfrom pathlib import Path"}),
            "language=py",
        ),
        (
            json!({"language":"js","code":"for n in [3,4]:\n    print(n)"}),
            "language=py",
        ),
        (
            json!({"language":"js","code":"for n in ('03','04'): print(n)"}),
            "language=py",
        ),
        (json!({"language":"py","code":"const x = 1"}), "language=js"),
    ] {
        let output = tool.call(&context(&workspace, &config), &args);
        assert!(
            output.is_error && output.text.contains(hint),
            "{args}: {}",
            output.text
        );
        assert!(!output.text.contains("node:internal"));
        let data = output.data.as_ref().unwrap();
        assert_eq!(data["call_form"]["kind"], "invalid_arguments");
        assert_eq!(data["call_form"]["executed"], false);
        assert_eq!(
            output.execution.effects,
            crate::runtime::execution::Effects::None
        );
    }
    assert_eq!(tool.js.cell.pid.load(Ordering::Acquire), 0);
}

#[test]
fn eval_allows_shared_syntax_and_embedded_source() {
    for code in [
        "print(1)",
        "for (const n of [3,4]) console.log(n)",
        "for (n in {x:1}) {}",
        "`for n in [3,4]:`",
        "import('fs')",
        "const s = `\nimport pathlib\n`",
        "import x from 'pkg'",
    ] {
        assert_eq!(validate_cell_language("js", code), Ok(()), "{code}");
    }
    for code in [
        "import pathlib,json,collections",
        "s = '''\nconst x = 1\n'''",
        "let = 1",
    ] {
        assert_eq!(validate_cell_language("py", code), Ok(()), "{code}");
    }
}

#[test]
fn invalid_cell_code_has_a_language_specific_retry_without_effects() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = Workspace::new(dir.path()).unwrap();
    let config = Config::default();
    let tool = EvalTool::new(config.eval.clone(), config.kernel.clone());
    for language in ["js", "py"] {
        for code in [None, Some(json!(null)), Some(json!([])), Some(json!(" \n"))] {
            let mut args = json!({"language":language});
            if let Some(code) = code {
                args["code"] = code;
            }
            let output = tool.call(&context(&workspace, &config), &args);
            assert!(output.is_error, "{args}: {}", output.text);
            let example = format!(r#"{{"language":"{language}","code":"1 + 1"}}"#);
            assert!(output.text.contains(&example), "{args}: {}", output.text);
            assert_eq!(
                output.execution.effects,
                crate::runtime::execution::Effects::None
            );
        }
    }
}

/// A Python cell whose interpreter cannot be resolved names JavaScript eval when it resolves.
#[test]
fn a_missing_python_points_to_javascript_only_when_it_resolves() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = crate::tools::Workspace::new(dir.path()).unwrap();
    let mut config = Config::default();
    config.eval.default_language = EvalLanguage::Both;
    config.kernel.python = "/missing-dial-test-python".into();
    for node in [config.eval.node.clone(), "/missing-dial-test-node".into()] {
        config.eval.node = node;
        let tool = EvalTool::new(config.eval.clone(), config.kernel.clone());
        let output = tool.call(
            &context(&workspace, &config),
            &json!({"language":"py","code":"1"}),
        );
        assert!(output.is_error, "{}", output.text);
        let js = installed_languages(dir.path(), &config).contains(&"js");
        assert_eq!(
            output.text.contains("JavaScript eval is available"),
            js,
            "{}",
            output.text
        );
        if js {
            assert!(
                output
                    .text
                    .contains("cannot verify Python-specific behavior")
            );
        }
    }
}

#[cfg(unix)]
#[test]
fn installed_languages_reports_only_resolvable_operator_runtimes() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let operator = tempfile::tempdir().unwrap();
    let python = operator.path().join("python-fixture");
    std::fs::write(&python, "#!/bin/sh\n").unwrap();
    std::fs::set_permissions(&python, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut config = Config::default();
    config.eval.default_language = EvalLanguage::Both;
    config.eval.node = "/missing-dial-test-node".into();
    config.kernel.python = "/missing-dial-test-python".into();
    assert!(python_languages(dir.path(), &config).is_empty());
    if !super::embedded_js_available() {
        assert!(matches!(runtime_readiness(dir.path(), &config),
            crate::tools::surface::catalog::Readiness::MissingPrerequisite { reason }
            if reason.contains("Loading eval does not install")));
    }
    let guidance = runtime_guidance(dir.path(), &config);
    let js_state = if super::embedded_js_available() {
        "JavaScript resolved: embedded QuickJS"
    } else {
        "JavaScript not found"
    };
    assert!(guidance.contains(js_state), "{guidance}");
    assert!(guidance.contains("Python not found"), "{guidance}");
    assert!(!guidance.contains("prefer Python"));
    assert_eq!(
        guidance.contains("language=js"),
        super::embedded_js_available()
    );
    assert!(!guidance.contains("language=py"));
    config.kernel.python = python.to_str().unwrap().into();
    assert_eq!(python_languages(dir.path(), &config), ["py"]);
    let guidance = runtime_guidance(dir.path(), &config);
    assert!(guidance.contains("Python resolved") && guidance.contains("language=py"));
    config.eval.node = python.to_str().unwrap().into(); // an operator-owned executable fixture
    let guidance = runtime_guidance(dir.path(), &config);
    assert!(guidance.contains("JavaScript resolved: Node"));
    assert!(guidance.contains("language=py; prefer Python first"));
    assert!(guidance.contains("language=js"));
    assert!(guidance.contains("Use the target runtime for checks"));
    assert!(guidance.contains("await import('pkg')"));
    assert!(guidance.contains("installed project packages"));
    assert!(guidance.contains("packages may differ"));
    assert!(!guidance.contains("bundled stdlib only"));
    // A launcher inside the editable workspace is never an operator-installed runtime.
    let planted = dir.path().join("python-fixture");
    std::fs::copy(&python, &planted).unwrap();
    std::fs::set_permissions(&planted, std::fs::Permissions::from_mode(0o755)).unwrap();
    config.kernel.python = planted.to_str().unwrap().into();
    assert!(python_languages(dir.path(), &config).is_empty());
    // An aliased workspace must not hide a planted runtime from the containment check.
    let aliases = tempfile::tempdir().unwrap();
    let alias = aliases.path().join("workspace");
    std::os::unix::fs::symlink(dir.path(), &alias).unwrap();
    assert!(python_languages(&alias, &config).is_empty());

    // An explicitly selected venv can resolve an external base interpreter even when the
    // configured fallback is missing. Readiness must use startup's same environment selection.
    let venv = dir.path().join(".venv");
    std::fs::create_dir_all(venv.join("bin")).unwrap();
    std::fs::write(
        venv.join("pyvenv.cfg"),
        "include-system-site-packages = false\n",
    )
    .unwrap();
    std::os::unix::fs::symlink(&python, venv.join("bin/python")).unwrap();
    config.kernel.python = "/missing-dial-test-python".into();
    config.kernel.venv = ".venv".into();
    assert_eq!(python_languages(dir.path(), &config), ["py"]);
    std::fs::remove_file(venv.join("bin/python")).unwrap();
    std::fs::copy(&python, venv.join("bin/python")).unwrap();
    assert!(
        python_languages(dir.path(), &config).is_empty(),
        "a workspace-owned copy is still not an operator interpreter"
    );
}

#[test]
fn unknown_language_or_action_is_refused_before_any_runtime_starts() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = crate::tools::Workspace::new(dir.path()).unwrap();
    let config = Config::default();
    for (args, expected) in [
        (
            json!({"language":"ruby","code":"1"}),
            "unsupported eval language",
        ),
        (
            json!({"language":"py","action":"restart"}),
            "unsupported eval action",
        ),
    ] {
        let tool = EvalTool::new(config.eval.clone(), config.kernel.clone());
        let result = tool.run(
            &context(&workspace, &config),
            &args,
            &AtomicBool::new(false),
            &no_background,
            &mut |_| unreachable!(),
            &AtomicBool::new(false),
        );
        let error = result.err().unwrap().to_string();
        assert!(error.contains(expected), "{args}: {error}");
        assert_eq!(tool.js.cell.pid.load(Ordering::Acquire), 0, "{args}");
    }
}

#[test]
fn idle_cancel_does_not_claim_to_discard_an_absent_namespace() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = crate::tools::Workspace::new(dir.path()).unwrap();
    let config = Config::default();
    let tool = EvalTool::new(config.eval.clone(), config.kernel.clone());
    let result = tool
        .run(
            &context(&workspace, &config),
            &json!({"action":"cancel"}),
            &AtomicBool::new(false),
            &no_background,
            &mut |_| unreachable!(),
            &AtomicBool::new(false),
        )
        .map(settled)
        .unwrap();
    assert_eq!(
        result,
        json!({"cancelled":false,"namespace_discarded":false})
    );
    assert!(!tool.js.cell.interrupt.load(Ordering::Acquire));
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn cancel_reports_and_preserves_idle_namespace_but_discards_active_namespace() {
    use std::time::{Duration, Instant};

    let dir = tempfile::tempdir().unwrap();
    // Exercise the real Node driver and mandatory process fence, without filesystem isolation.
    let workspace = crate::tools::Workspace::new(dir.path())
        .unwrap()
        .without_sandbox();
    let config = Config::default();
    let tool = EvalTool::new(config.eval.clone(), config.kernel.clone());
    let run = |args: Value| {
        tool.run(
            &context(&workspace, &config),
            &args,
            &AtomicBool::new(false),
            &no_background,
            &mut |_| unreachable!(),
            &AtomicBool::new(false),
        )
        .map(settled)
        .unwrap()
    };
    assert!(run(json!({"language":"js","code":"const kept = 42"}))["error"].is_null());
    let pid = tool.js.cell.pid.load(Ordering::Acquire);
    assert!(pid > 0);
    assert_eq!(
        run(json!({"action":"cancel","language":"js"})),
        json!({"cancelled":false,"namespace_discarded":false})
    );
    assert_eq!(run(json!({"language":"js","code":"kept"}))["value"], "42");
    assert_eq!(tool.js.cell.pid.load(Ordering::Acquire), pid);

    let started = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let started_ref = &started;
        let tool_ref = &tool;
        let workspace_ref = &workspace;
        let config_ref = &config;
        let running = scope.spawn(move || {
            tool_ref.run(
                &context(workspace_ref, config_ref),
                &json!({"language":"js","code":"while (true) {}"}),
                &AtomicBool::new(false),
                &no_background,
                &mut |_| unreachable!(),
                started_ref,
            )
        });
        let end = Instant::now() + Duration::from_secs(5);
        while !started.load(Ordering::Acquire) && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(started.load(Ordering::Acquire), "cell never started");
        assert_eq!(
            run(json!({"action":"cancel","language":"js"})),
            json!({"cancelled":true,"namespace_discarded":true})
        );
        assert!(running.join().unwrap().is_err());
    });
    assert_eq!(tool.js.cell.pid.load(Ordering::Acquire), 0);
    assert!(tool.js.cell.session.lock().is_none());
    let fresh = run(json!({"language":"js","code":"typeof kept"}));
    assert_eq!(fresh["value"], "'undefined'");
}

#[cfg(target_os = "macos")]
fn background_tool(config: &Config) -> Arc<dyn Tool> {
    crate::tools::exec::background::tools(config)
        .into_iter()
        .next()
        .expect("the background tool is registered")
}

#[cfg(target_os = "macos")]
fn threshold_config(secs: u64) -> Config {
    let mut config = Config::default();
    config.shell.auto_background_secs = secs;
    config
}

#[cfg(target_os = "macos")]
fn unsandboxed(dir: &tempfile::TempDir) -> crate::tools::Workspace {
    crate::tools::Workspace::new(dir.path())
        .unwrap()
        .without_sandbox()
}

#[cfg(target_os = "macos")]
fn run_cell(
    tool: &EvalTool,
    ctx: &ToolContext<'_>,
    args: Value,
    adopt: &dyn Fn(AdoptedJob) -> Result<String, String>,
) -> Result<CellOutcome, String> {
    tool.run(
        ctx,
        &args,
        &AtomicBool::new(false),
        adopt,
        &mut |_| unreachable!(),
        &AtomicBool::new(false),
    )
    .map_err(|error| error.to_string())
}

#[cfg(target_os = "macos")]
fn bg_output(bg: &dyn Tool, ctx: &ToolContext<'_>, name: &str) -> String {
    let out = bg.call(ctx, &json!({"action":"wait","name":name,"timeout":30}));
    assert!(!out.is_error, "{}", out.text);
    out.text
}

#[cfg(target_os = "macos")]
fn moved_job(outcome: CellOutcome) -> String {
    match outcome {
        CellOutcome::Moved(job, _) => job,
        CellOutcome::Value(value) => panic!("expected a background move, got {value}"),
    }
}

#[cfg(target_os = "macos")]
#[test]
fn slow_cell_moves_at_the_threshold_and_its_display_output_moves_with_it() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = unsandboxed(&dir);
    let config = threshold_config(1);
    let tool = EvalTool::new(config.eval.clone(), config.kernel.clone());
    let bg = background_tool(&config);
    let ctx = context(&workspace, &config);
    let adopt = |job: AdoptedJob| bg.adopt_job(job);
    let outcome = run_cell(
        &tool,
        &ctx,
        json!({"language":"js","code":"__dial_display__('before'); await new Promise(r => setTimeout(r, 2500)); 'done'"}),
        &adopt,
    )
    .unwrap();
    let job = moved_job(outcome);
    let output = bg_output(bg.as_ref(), &ctx, &job);
    assert!(output.contains("before"), "{output}");
    assert!(output.contains("done"), "{output}");
}

/// A pinned cell leaves the foreground only when idle: neither work nor a slow host call counts.
#[cfg(target_os = "macos")]
#[test]
fn a_pinned_cell_moves_once_it_looks_stuck_but_not_while_working_or_calling_tools() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = unsandboxed(&dir);
    // (code, automatic handoff seconds, moves)
    for (code, handoff, moves) in [
        (
            "await new Promise(r => setTimeout(r, 8000)); 'late'",
            60,
            true,
        ),
        (
            "await new Promise(r => setTimeout(r, 2500)); 'late'",
            0,
            false,
        ),
        (
            "const t = Date.now(); while (Date.now() - t < 2500); 'busy'",
            60,
            false,
        ),
        ("await tool.probe({}); 'called'", 60, false),
    ] {
        let config = threshold_config(handoff);
        let tool = EvalTool::new(config.eval.clone(), config.kernel.clone());
        let bg = background_tool(&config);
        let ctx = context(&workspace, &config);
        crate::tools::exec::shell::tests::hasten_idle(true);
        let outcome = tool.run(
            &ctx,
            &json!({"language":"js","code":code,"background":false}),
            &AtomicBool::new(false),
            &|job: AdoptedJob| bg.adopt_job(job),
            &mut |_| {
                std::thread::sleep(std::time::Duration::from_millis(2500));
                ToolOutput::structured(json!({"ok":true}))
            },
            &AtomicBool::new(false),
        );
        crate::tools::exec::shell::tests::hasten_idle(false);
        match outcome.map_err(|error| error.to_string()).unwrap() {
            CellOutcome::Moved(job, stall) => {
                assert!(moves, "{code}");
                assert!(stall.unwrap().contains("almost no CPU use"));
                let output = bg_output(bg.as_ref(), &ctx, &job);
                assert!(output.contains("late"), "{output}");
            }
            CellOutcome::Value(value) => assert!(!moves, "{code}: {value}"),
        }
    }
}

/// Notebook semantics through the Node runtime: an edited cell re-runs with its own top-level
/// declarations, and a cell that threw after declaring a name does not poison that name. The
/// embedded engine re-executes the `dial` binary, so its counterpart lives in `embedded/tests.rs`.
#[cfg(target_os = "macos")]
#[test]
fn edited_js_cells_redeclare_their_top_level_names() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = unsandboxed(&dir);
    let config = Config::default();
    if resolve_operator_executable(dir.path(), &config.eval.node, "eval.node").is_err() {
        return;
    }
    let tool = EvalTool::new(config.eval.clone(), config.kernel.clone());
    let ctx = context(&workspace, &config);
    let adopt = |_: AdoptedJob| Err("no background".to_owned());
    let cell = |code: &str| {
        settled(
            run_cell(
                &tool,
                &ctx,
                json!({"language":"js","code":code,"background":false}),
                &adopt,
            )
            .unwrap(),
        )
    };
    assert_eq!(cell(REDECLARED_CELLS[0])["error"], Value::Null);
    let thrown = cell(REDECLARED_CELLS[1]);
    assert!(thrown["error"].as_str().is_some(), "{thrown}");
    let rerun = cell(REDECLARED_CELLS[2]);
    assert_eq!(rerun["error"], Value::Null, "{rerun}");
    assert_eq!(rerun["value"], json!("17"), "{rerun}");
}

/// Declares, throws after declaring `fs`, then re-declares everything; the last value is 17.
#[cfg(any(target_os = "macos", feature = "embedded-js"))]
pub(super) const REDECLARED_CELLS: [&str; 3] = [
    "const a = 1; class C {}; let t = 3;",
    "const fs = undefinedName.x;",
    "const a = 2; class C { v() { return 4 } }; let t; const fs = 1;\na + new C().v() + fs + (t === undefined ? 10 : 0)",
];

#[cfg(target_os = "macos")]
#[test]
fn moved_cell_is_a_launch_receipt_not_an_uncertain_effect() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = unsandboxed(&dir);
    let config = threshold_config(1);
    let tool = EvalTool::new(config.eval.clone(), config.kernel.clone());
    let bg = background_tool(&config);
    let ctx = context(&workspace, &config);
    let adopt = |job: AdoptedJob| bg.adopt_job(job);
    let out = tool.call_with_dispatch(
        &ctx,
        &json!({"language":"js","code":"await new Promise(r => setTimeout(r, 2500)); 'done'"}),
        &|_| {},
        &AtomicBool::new(false),
        &adopt,
        &mut |_| unreachable!(),
    );
    assert!(!out.is_error, "{}", out.text);
    assert_ne!(
        crate::tools::surface::outcome::effects(&out),
        crate::tools::surface::outcome::Effects::Unknown
    );
    let job = out.data.as_ref().unwrap()["background_job"]
        .as_str()
        .expect("the hand-off names its job")
        .to_owned();
    assert!(bg_output(bg.as_ref(), &ctx, &job).contains("done"));
}

#[cfg(target_os = "macos")]
#[test]
fn macos_eval_runs_under_the_workspace_sandbox_with_the_fork_fence() {
    for sandboxed in [false, true] {
        if sandboxed && !crate::tools::exec::sandbox::require_for_test() {
            continue;
        }
        let dir = tempfile::tempdir().unwrap();
        // Dial's default dev policy: interpreters outside system paths (pyenv, Homebrew) load.
        let workspace = crate::tools::Workspace::new(dir.path()).unwrap();
        let workspace = if sandboxed {
            workspace.with_policy(crate::tools::exec::sandbox::Policy::Dev {
                deny_read: Vec::new(),
                extra_write: Vec::new(),
                allow_network: false,
                serial_ports: false,
            })
        } else {
            workspace.without_sandbox()
        };
        let config = threshold_config(0);
        let tool = EvalTool::new(config.eval.clone(), config.kernel.clone());
        let ctx = context(&workspace, &config);
        let run = |code: &str| {
            settled(
                run_cell(
                    &tool,
                    &ctx,
                    json!({"language":"py","code":code,"background":false}),
                    &no_background,
                )
                .unwrap_or_else(|error| panic!("sandboxed={sandboxed}: {error}")),
            )
        };
        let result = run("open('written', 'w').write('ok')");
        assert!(result["error"].is_null(), "sandboxed={sandboxed}: {result}");
        assert!(dir.path().join("written").exists(), "sandboxed={sandboxed}");
        for code in [
            "import os\nos.fork()",
            "import os,sys\nos.posix_spawn(sys.executable,[sys.executable,'-c','pass'],os.environ)",
        ] {
            let result = run(code);
            assert!(
                result["error"]
                    .as_str()
                    .is_some_and(|error| error.contains("PermissionError")),
                "sandboxed={sandboxed}: {result}"
            );
        }
    }
}

#[cfg(target_os = "macos")]
#[test]
fn an_interpreter_that_never_starts_is_a_known_failure_not_an_uncertain_effect() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let workspace = unsandboxed(&dir);
    let launcher = tempfile::tempdir().unwrap();
    let node = launcher.path().join("node");
    std::fs::write(&node, "#!/bin/sh\necho launch refused >&2\nexit 71\n").unwrap();
    std::fs::set_permissions(&node, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut config = threshold_config(0);
    config.eval.node = node.to_str().unwrap().into();
    let tool = EvalTool::new(config.eval.clone(), config.kernel.clone());
    let ctx = context(&workspace, &config);
    let out = tool.call_with_dispatch(
        &ctx,
        &json!({"language":"js","code":"'never'","background":false}),
        &|_| {},
        &AtomicBool::new(false),
        &no_background,
        &mut |_| unreachable!(),
    );
    assert!(out.is_error, "{}", out.text);
    assert_ne!(
        crate::tools::surface::outcome::effects(&out),
        crate::tools::surface::outcome::Effects::Unknown,
        "{}",
        out.text
    );
    assert!(out.text.contains("did not start"), "{}", out.text);
}

#[cfg(target_os = "macos")]
#[test]
fn background_true_moves_at_once_and_background_false_stays_foreground() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = unsandboxed(&dir);
    let config = threshold_config(1);
    let tool = EvalTool::new(config.eval.clone(), config.kernel.clone());
    let bg = background_tool(&config);
    let ctx = context(&workspace, &config);
    let adopt = |job: AdoptedJob| bg.adopt_job(job);
    let job = moved_job(
        run_cell(
            &tool,
            &ctx,
            json!({"language":"js","code":"await new Promise(r => setTimeout(r, 800)); 2","background":true}),
            &adopt,
        )
        .unwrap(),
    );
    assert!(bg_output(bg.as_ref(), &ctx, &job).contains('2'));
    let foreground = run_cell(
        &tool,
        &ctx,
        json!({"language":"js","code":"await new Promise(r => setTimeout(r, 1500)); 7","background":false}),
        &adopt,
    )
    .map(settled)
    .unwrap();
    assert_eq!(foreground["value"], "7");
}

#[cfg(target_os = "macos")]
#[test]
fn a_moved_cell_that_throws_fails_its_job_and_keeps_the_runtime() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = unsandboxed(&dir);
    let config = threshold_config(1);
    let tool = EvalTool::new(config.eval.clone(), config.kernel.clone());
    let bg = background_tool(&config);
    let ctx = context(&workspace, &config);
    let adopt = |job: AdoptedJob| bg.adopt_job(job);
    let job = moved_job(
        run_cell(
            &tool,
            &ctx,
            json!({"language":"js","code":"await new Promise(r => setTimeout(r, 300)); throw new Error('bad input')","background":true}),
            &adopt,
        )
        .unwrap(),
    );
    let output = bg.call(&ctx, &json!({"action":"wait","name":job,"timeout":20}));
    assert!(output.is_error, "{}", output.text);
    assert!(output.text.contains("exited (failed)") && output.text.contains("bad input"));
    let data = output.data.unwrap();
    assert_eq!(data["eval"]["runtime_state"], "ready");
    assert_eq!(data["eval"]["namespace_retained"], true);
    let next = run_cell(&tool, &ctx, json!({"language":"js","code":"1"}), &adopt)
        .map(settled)
        .unwrap();
    assert_eq!(next["value"], "1");
}

#[cfg(target_os = "macos")]
#[test]
fn a_moved_cell_keeps_the_runtime_busy_until_its_job_finishes() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = unsandboxed(&dir);
    let config = threshold_config(1);
    let tool = EvalTool::new(config.eval.clone(), config.kernel.clone());
    let bg = background_tool(&config);
    let ctx = context(&workspace, &config);
    let adopt = |job: AdoptedJob| bg.adopt_job(job);
    let job = moved_job(
        run_cell(
            &tool,
            &ctx,
            json!({"language":"js","code":"await new Promise(r => setTimeout(r, 2500)); 1","background":true}),
            &adopt,
        )
        .unwrap(),
    );
    let busy = run_cell(&tool, &ctx, json!({"language":"js","code":"1"}), &adopt)
        .err()
        .unwrap();
    assert!(
        busy.contains(&format!("runtime busy in background job {job}")),
        "{busy}"
    );
    bg_output(bg.as_ref(), &ctx, &job);
    let fresh = run_cell(&tool, &ctx, json!({"language":"js","code":"1"}), &adopt)
        .map(settled)
        .unwrap();
    assert_eq!(fresh["value"], "1");
}

#[cfg(target_os = "macos")]
#[test]
fn host_callbacks_from_a_moved_cell_are_refused_with_the_acceptance_message() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = unsandboxed(&dir);
    let config = threshold_config(1);
    let tool = EvalTool::new(config.eval.clone(), config.kernel.clone());
    let bg = background_tool(&config);
    let ctx = context(&workspace, &config);
    let adopt = |job: AdoptedJob| bg.adopt_job(job);
    let job = moved_job(
        run_cell(
            &tool,
            &ctx,
            json!({"language":"js","code":"await new Promise(r => setTimeout(r, 1500)); (() => { try { tool.bg({action:'list'}); return 'ok'; } catch (e) { return 'refused: ' + e.message; } })()"}),
            &adopt,
        )
        .unwrap(),
    );
    let output = bg_output(bg.as_ref(), &ctx, &job);
    assert!(
        output.contains(
            "this cell was moved to the background; host tool calls are unavailable there"
        ),
        "{output}"
    );
}

#[cfg(target_os = "macos")]
#[test]
fn killing_a_moved_cell_frees_the_runtime_for_the_next_cell() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = unsandboxed(&dir);
    let config = threshold_config(1);
    let tool = EvalTool::new(config.eval.clone(), config.kernel.clone());
    let bg = background_tool(&config);
    let ctx = context(&workspace, &config);
    let adopt = |job: AdoptedJob| bg.adopt_job(job);
    let job = moved_job(
        run_cell(
            &tool,
            &ctx,
            json!({"language":"js","code":"await new Promise(r => setTimeout(r, 30000)); 1","background":true}),
            &adopt,
        )
        .unwrap(),
    );
    let killed = bg.call(&ctx, &json!({"action":"kill","name":job}));
    assert!(!killed.is_error, "{}", killed.text);
    // Kill forgets the entry, so the job cannot be waited on. The killed cell's thread releases the
    // runtime shortly after the kill, so retry the next cell until it is no longer busy.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let next = loop {
        match run_cell(&tool, &ctx, json!({"language":"js","code":"1+1"}), &adopt) {
            Ok(outcome) => break settled(outcome),
            Err(error)
                if error.contains("runtime busy") && std::time::Instant::now() < deadline =>
            {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            Err(error) => panic!("{error}"),
        }
    };
    assert_eq!(next["value"], "2");
}

#[cfg(target_os = "macos")]
#[test]
fn refused_adoption_keeps_the_cell_in_the_foreground_with_a_notice() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = unsandboxed(&dir);
    let config = threshold_config(1);
    let tool = EvalTool::new(config.eval.clone(), config.kernel.clone());
    let ctx = context(&workspace, &config);
    let refuse = |_: AdoptedJob| -> Result<String, String> { Err("test: table full".to_owned()) };
    let value = run_cell(
        &tool,
        &ctx,
        json!({"language":"js","code":"await new Promise(r => setTimeout(r, 1500)); 5"}),
        &refuse,
    )
    .map(settled)
    .unwrap();
    assert_eq!(value["value"], "5");
    let stdout = value["stdout"].as_str().unwrap_or_default();
    assert!(
        stdout.contains(
            "backgrounding unavailable: test: table full; the cell stayed in the foreground"
        ),
        "{stdout}"
    );
}

#[cfg(target_os = "macos")]
#[test]
fn a_full_background_table_keeps_the_cell_in_the_foreground_with_a_notice() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = unsandboxed(&dir);
    let config = threshold_config(1);
    let tool = EvalTool::new(config.eval.clone(), config.kernel.clone());
    let bg = background_tool(&config);
    let ctx = context(&workspace, &config);
    for index in 0..8 {
        let out = bg.call(
            &ctx,
            &json!({"action":"start","name":format!("filler{index}"),"command":"sleep 30"}),
        );
        assert!(!out.is_error, "{}", out.text);
    }
    let adopt = |job: AdoptedJob| bg.adopt_job(job);
    let value = run_cell(
        &tool,
        &ctx,
        json!({"language":"js","code":"await new Promise(r => setTimeout(r, 1500)); 9"}),
        &adopt,
    )
    .map(settled)
    .unwrap();
    assert_eq!(value["value"], "9");
    let stdout = value["stdout"].as_str().unwrap_or_default();
    assert!(
        stdout.contains("backgrounding unavailable: 8 background processes are already running"),
        "{stdout}"
    );
    let killed = bg.call(&ctx, &json!({"action":"kill","all":true}));
    assert!(!killed.is_error, "{}", killed.text);
}

#[cfg(target_os = "macos")]
#[test]
fn native_callback_receipts_and_image_references_survive_eval_without_trusting_payload_claims() {
    use crate::runtime::execution::NativeCapture;
    let dir = tempfile::tempdir().unwrap();
    let workspace = unsandboxed(&dir);
    let config = threshold_config(0);
    let tool = EvalTool::new(config.eval.clone(), config.kernel.clone());
    let ctx = context(&workspace, &config);
    let capture = NativeCapture::new(b"pixels", "image/png", Some("window:7".into()));
    let reference = json!({"sha256":capture.sha256,"inline":"cGl4ZWxz"});
    for native in [false, true] {
        let out = tool.call_with_dispatch(
            &ctx,
            &json!({"language":"js","code":"tool.capture({}); 'done'", "background":false}),
            &|_| {},
            &AtomicBool::new(false),
            &no_background,
            &mut |callback| {
                assert!(matches!(callback, ToolCallback::Call { name, .. } if name == "capture"));
                let output = ToolOutput::structured(json!({"captures":[capture],
                    "images":[{"reference":reference}]}));
                if native {
                    output.with_captures(vec![capture.clone()])
                } else {
                    output
                }
            },
        );
        assert!(!out.is_error, "{}", out.text);
        if native {
            assert_eq!(out.execution.captures, vec![capture.clone()]);
            assert_eq!(out.data.unwrap()["dial_images"], json!([reference]));
        } else {
            assert!(out.execution.captures.is_empty());
            assert!(out.data.unwrap().get("dial_images").is_none());
        }
    }
}

#[cfg(target_os = "macos")]
#[test]
fn eval_cannot_relabel_pixels_from_before_a_later_callback_as_current() {
    use crate::runtime::execution::NativeCapture;
    let dir = tempfile::tempdir().unwrap();
    let workspace = unsandboxed(&dir);
    let config = threshold_config(0);
    let tool = EvalTool::new(config.eval.clone(), config.kernel.clone());
    let ctx = context(&workspace, &config);
    let capture = NativeCapture::new(b"pixels", "image/png", Some("window:7".into()));
    let reference = json!({"sha256":capture.sha256,"inline":"cGl4ZWxz"});
    for (code, current) in [
        ("var old = tool.capture({}); tool.mutate({}); old", false),
        ("tool.mutate({}); tool.capture({})", true),
        ("tool.capture({}); tool.mutate({}); tool.capture({})", true),
        ("tool.capture({}); tool.schemas", true),
    ] {
        let out = tool.call_with_dispatch(
            &ctx,
            &json!({"language":"js","code":code, "background":false}),
            &|_| {},
            &AtomicBool::new(false),
            &no_background,
            &mut |callback| match callback {
                ToolCallback::Call { name, .. } if name == "capture" => {
                    ToolOutput::structured(json!({"images":[{"reference":reference}]}))
                        .with_captures(vec![capture.clone()])
                }
                ToolCallback::Call { name, .. } if name == "mutate" => {
                    ToolOutput::ok("changed".into())
                }
                ToolCallback::Schemas => ToolOutput::structured(json!([])),
                other => panic!("unexpected callback: {other:?}"),
            },
        );
        assert!(!out.is_error, "{}", out.text);
        if current {
            assert_eq!(out.execution.captures, vec![capture.clone()], "{code}");
            assert_eq!(
                out.data.unwrap()["dial_images"],
                json!([reference]),
                "{code}"
            );
        } else {
            assert!(out.execution.captures.is_empty(), "{code}");
            assert!(out.data.unwrap().get("dial_images").is_none(), "{code}");
        }
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn saved_json_precision_is_consumer_specific() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("value.json"), "9007199254740993").unwrap();
    let workspace = crate::tools::Workspace::new(dir.path())
        .unwrap()
        .without_sandbox();
    let mut config = Config::default();
    config.eval.default_language = EvalLanguage::Both;
    let tool = EvalTool::new(config.eval.clone(), config.kernel.clone());
    let ctx = context(&workspace, &config);
    let run = |language, code: &str| {
        settled(
            tool.run(
                &ctx,
                &json!({"language":language,"code":code,"background":false}),
                &AtomicBool::new(false),
                &no_background,
                &mut |callback| {
                    let ToolCallback::Call { name, arguments } = callback else {
                        panic!("unexpected callback: {callback:?}")
                    };
                    assert_eq!(name, "read");
                    crate::tools::execute(&workspace, &name, &arguments, 30)
                },
                &AtomicBool::new(false),
            )
            .unwrap(),
        )
    };
    let native = run(
        "py",
        "import json\nwith open('value.json') as f: number = json.load(f)\nassert type(number) is int and number == 9007199254740993\nnumber",
    );
    assert!(native["error"].is_null(), "{native}");
    assert_eq!(native["backend"], "python");
    assert_eq!(native["value"], "9007199254740993");
    if installed_languages(dir.path(), &config).contains(&"js") {
        let js = run(
            "js",
            "console.log(JSON.parse(await dial.readText('value.json')))",
        );
        assert!(js["error"].is_null(), "{js}");
        assert!(matches!(js["backend"].as_str(), Some("quickjs" | "node")));
        assert_eq!(js["stdout"].as_str().unwrap().trim(), "9007199254740992");
    }
}

#[cfg(target_os = "linux")]
#[test]
fn native_linux_python_eval_keeps_state_callbacks_and_threads_with_mandatory_fence() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = crate::tools::Workspace::new(dir.path())
        .unwrap()
        .without_sandbox();
    let config = Config::default();
    let tool = EvalTool::new(config.eval.clone(), config.kernel.clone());
    let mut callbacks = 0;
    for (code, expected) in [
        (
            "kept = 40\nimport threading\nvalues = []\nt = threading.Thread(target=lambda: values.append(2))\nt.start(); t.join()\nkept + values[0]",
            "42",
        ),
        (
            "answer = tool.call('read', {'path':'fixture'})\nkept + answer['data']['value']",
            "42",
        ),
        (
            "import os, errno\ntry:\n    child = os.fork()\nexcept OSError as error:\n    assert error.errno == errno.EPERM\nelse:\n    if child == 0: os._exit(91)\n    os.waitpid(child, 0)\n    raise AssertionError('process escaped')\nkept",
            "40",
        ),
    ] {
        let value = tool.run(
            &context(&workspace, &config),
            &json!({"language":"py", "code":code, "background":false}),
            &AtomicBool::new(false),
            &no_background,
            &mut |callback| {
                assert!(matches!(callback, ToolCallback::Call { name, arguments } if name == "read" && arguments["path"] == "fixture"));
                callbacks += 1;
                ToolOutput::structured(json!({"value":2}))
            },
            &AtomicBool::new(false),
        ).map(settled).unwrap();
        assert!(value["error"].is_null(), "{value}");
        assert_eq!(value["value"], expected, "{code}");
    }
    assert_eq!(callbacks, 1);
    assert!(
        !tool
            .call(
                &context(&workspace, &config),
                &json!({"language":"py", "action":"reset"})
            )
            .is_error
    );
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn generated_artifact_cell_validates_saved_values_and_preserves_write_failures() {
    for (outcome, source_text, expected_total, callback) in [
        (
            "saved",
            "status,value\npaid,2\nunpaid,90\npaid,8\n",
            10,
            "tool.write(arguments)",
        ),
        (
            "saved",
            "status,value\npaid,6\nunpaid,90\npaid,11\n",
            17,
            "tool.write(arguments)",
        ),
        (
            "saved",
            "status,value\npaid,2\nunpaid,90\npaid,8\n",
            10,
            "await tool.write(arguments)",
        ),
        (
            "saved",
            "status,value\npaid,2\nunpaid,90\npaid,8\n",
            10,
            "await tool.call('write', arguments)",
        ),
        (
            "denied",
            "status,value\npaid,2\nunpaid,90\npaid,8\n",
            10,
            "tool.write(arguments)",
        ),
        (
            "denied",
            "status,value\npaid,2\nunpaid,90\npaid,8\n",
            10,
            "await tool.write(arguments)",
        ),
        (
            "corrupted",
            "status,value\npaid,2\nunpaid,90\npaid,8\n",
            10,
            "tool.write(arguments)",
        ),
        (
            "corrupted",
            "status,value\npaid,2\nunpaid,90\npaid,8\n",
            10,
            "await tool.write(arguments)",
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let workspace = crate::tools::Workspace::new(dir.path())
            .unwrap()
            .without_sandbox();
        let config = Config::default();
        let tool = EvalTool::new(config.eval.clone(), config.kernel.clone());
        let path = dir.path().join("summary.json");
        let source = dir.path().join("values.csv");
        std::fs::write(&source, source_text).unwrap();
        let code = format!(
            "from pathlib import Path\nimport csv, io, json\nsource = {}\noriginal = Path(source).read_bytes()\nrows = list(csv.DictReader(io.StringIO(original.decode('utf-8'))))\npaid = [row for row in rows if row['status'] == 'paid']\ncomputed = {{'count': len(paid), 'total': sum(int(row['value']) for row in paid)}}\npath = {}\ncontent = json.dumps(computed)\narguments = {{'path': path, 'content': content}}\nreceipt = {callback}\nassert isinstance(receipt, dict) and receipt['is_error'] is False\nassert json.loads(json.dumps(receipt)) == receipt\nassert (await receipt) is receipt\nassert (await receipt) is receipt\nsaved = json.loads(Path(path).read_text())\nassert saved == computed, 'saved artifact differs from computed values'\nassert set(saved) == {{'count', 'total'}} and isinstance(saved['count'], int) and isinstance(saved['total'], int)\nassert Path(source).read_bytes() == original, 'source changed'\nprint('validated paid totals')",
            serde_json::to_string(&source).unwrap(),
            serde_json::to_string(&path).unwrap()
        );
        let mut writes = 0;
        let result = tool
            .run(
                &context(&workspace, &config),
                &json!({"language":"py", "code":code, "background":false}),
                &AtomicBool::new(false),
                &no_background,
                &mut |callback| {
                    let ToolCallback::Call { name, arguments } = callback else {
                        panic!("unexpected callback: {callback:?}");
                    };
                    assert_eq!(name, "write");
                    writes += 1;
                    if outcome == "denied" {
                        return ToolOutput::err("fixture: write approval denied");
                    }
                    let output = crate::tools::execute(&workspace, &name, &arguments, 30);
                    assert!(!output.is_error, "{}", output.text);
                    if outcome == "corrupted" {
                        std::fs::write(&path, r#"{"count": 0, "total": 0}"#).unwrap();
                    }
                    output
                },
                &AtomicBool::new(false),
            )
            .map(settled)
            .unwrap();
        assert_eq!(writes, 1, "{outcome}: must not replay the write");
        assert_eq!(std::fs::read(&source).unwrap(), source_text.as_bytes());
        let stdout = result["stdout"].as_str().unwrap_or_default();
        match outcome {
            "saved" => {
                assert!(result["error"].is_null(), "{result}");
                assert!(stdout.contains("validated paid totals"), "{result}");
                assert_eq!(
                    serde_json::from_slice::<Value>(&std::fs::read(&path).unwrap()).unwrap(),
                    json!({"count": 2, "total": expected_total})
                );
            }
            "denied" => {
                assert!(
                    result["error"]
                        .as_str()
                        .unwrap()
                        .contains("approval denied"),
                    "{result}"
                );
                assert!(!path.exists(), "denied callback wrote the artifact");
                assert!(!stdout.contains("validated"), "{result}");
            }
            "corrupted" => {
                assert!(
                    result["error"]
                        .as_str()
                        .unwrap()
                        .contains("saved artifact differs"),
                    "{result}"
                );
                assert_eq!(
                    std::fs::read_to_string(&path).unwrap(),
                    r#"{"count": 0, "total": 0}"#
                );
                assert!(!stdout.contains("validated"), "{result}");
            }
            other => panic!("unknown fixture outcome: {other}"),
        }
    }
}
