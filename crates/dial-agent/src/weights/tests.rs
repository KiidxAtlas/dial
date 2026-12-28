use super::*;

fn mlx_checkpoint(root: &Path) -> PathBuf {
    let model = root.join("model");
    std::fs::create_dir(&model).unwrap();
    std::fs::write(model.join("config.json"), r#"{"model_type":"llama"}"#).unwrap();
    std::fs::write(model.join("model.safetensors"), "x").unwrap();
    model
}

fn config_for(root: &Path, model: &Path) -> Config {
    Config {
        state_dir: root.join("state"),
        user_dir: root.join("user"),
        python: PathBuf::from("/usr/bin/python3"),
        worker: root.join("worker.py"),
        model: model.to_string_lossy().into_owned(),
        worker_timeout_secs: 60,
        ..Config::default()
    }
}

#[cfg(unix)]
#[test]
fn job_lock_releases_duplicated_descriptors() {
    let root = tempfile::tempdir().unwrap();
    let config = config_for(root.path(), root.path());
    let held = lock(&config).unwrap();
    // A concurrent fork can retain this open file description until its exec.
    let inherited = held.0.try_clone().unwrap();
    assert!(lock(&config).is_err(), "a live job must remain exclusive");
    drop(held);
    let next = lock(&config).expect("a completed job must release inherited locks");
    assert!(lock(&config).is_err(), "the next live job is exclusive too");
    drop(next);
    drop(inherited);
    assert!(lock(&config).is_ok());
}

#[test]
fn operations_round_trip_and_unknown_names_are_refused() {
    for op in Operation::ALL {
        assert_eq!(Operation::parse(op.name()).unwrap(), op);
    }
    assert!(Operation::parse("train").is_err());
    assert!(!Operation::Map.loads_model() && !Operation::Stats.loads_model());
    assert!(Operation::Analyze.loads_model() && !Operation::Analyze.budgeted());
    assert!(Operation::Investigate.loads_model() && !Operation::Investigate.budgeted());
    assert!(Operation::Activations.loads_model() && Operation::Trace.loads_model());
    assert!(Operation::Generate.loads_model() && Operation::Direction.loads_model());
    // An edit rewrites tensors without a forward pass: it belongs to an experiment but is free.
    assert!(!Operation::Edit.loads_model() && Operation::Edit.budgeted());
    assert!(!Operation::Trace.budgeted() && Operation::Generate.budgeted());
}

#[test]
fn investigation_validates_budget_cases_and_unique_layers() {
    assert_eq!(
        arguments(Operation::Investigate, &json!({})).unwrap(),
        json!({"budget":24})
    );
    for input in [
        json!({"budget":0}),
        json!({"budget":257}),
        json!({"budget":11}),
        json!({"layers":[]}),
        json!({"layers":[0,0]}),
        json!({"layers":[-1]}),
        json!({"cases":[]}),
        json!({"layers":[0,1],"budget":12}),
    ] {
        assert!(
            arguments(Operation::Investigate, &input).is_err(),
            "{input}"
        );
    }
    let cases =
        json!([{"messages":[{"role":"user","content":"q"},{"role":"assistant","content":"a"}]}]);
    assert_eq!(
        arguments(
            Operation::Investigate,
            &json!({"cases":cases,"layers":[0],"budget":3,"ignored":true})
        )
        .unwrap(),
        json!({"cases":cases,"layers":[0],"budget":3})
    );
    let text = render(
        &json!({"op":"investigate", "case_count":1,"forward_passes":3,"budget":3,
        "restoration_checked":true, "layers":[{"layer":0,"delta":0.5,"cases":[{"case":0,"probe":"copy","delta":0.5}]}],
        "limits":"No individual-weight semantics established."}),
    );
    assert!(text.contains("3 / 3 single-case forward passes"));
    assert!(text.contains("case 0 (copy)"));
    assert!(text.contains("No individual-weight semantics"));
}

#[test]
fn arguments_keep_only_validated_worker_fields() {
    let pair = json!({"positive":[{"role":"user","content":"q"},{"role":"assistant","content":"a"}],
                      "negative":[{"role":"user","content":"q"},{"role":"assistant","content":"b"}]});
    let case =
        json!({"messages":[{"role":"user","content":"q"},{"role":"assistant","content":"a"}]});
    let cases: &[(Operation, Value, Result<Value, &str>)] = &[
        (Operation::Map, json!({"model":"/elsewhere"}), Ok(json!({}))),
        (
            Operation::Analyze,
            json!({"model":"/elsewhere"}),
            Ok(json!({})),
        ),
        (Operation::Map, json!([1]), Err("JSON object")),
        (
            Operation::Stats,
            json!({"prefix":"model.layers.3"}),
            Ok(json!({"prefix":"model.layers.3"})),
        ),
        (
            Operation::Stats,
            json!({"prefix":"x".repeat(513)}),
            Err("at most 512"),
        ),
        (Operation::Activations, json!({}), Err("pairs")),
        (Operation::Activations, json!({"pairs":[]}), Err("1–64")),
        (
            Operation::Activations,
            json!({"pairs":[{"positive":[]}]}),
            Err("pair 0"),
        ),
        (
            Operation::Activations,
            json!({"pairs":[pair.clone()]}),
            Ok(json!({"pairs":[pair]})),
        ),
        (
            Operation::Trace,
            json!({"cases":[{"messages":[{"role":"user","content":"q"}]}]}),
            Err("case 0"),
        ),
        (
            Operation::Trace,
            json!({"cases":[case.clone()]}),
            Ok(json!({"cases":[case.clone()],"mode":"layers"})),
        ),
        (
            Operation::Trace,
            json!({"cases":[case.clone()],"layers":[0,2]}),
            Ok(json!({"cases":[case.clone()],"mode":"layers","layers":[0,2]})),
        ),
        (
            Operation::Trace,
            json!({"cases":[case.clone()],"layers":[-1]}),
            Err("zero-based"),
        ),
        (
            Operation::Trace,
            json!({"cases":[case.clone()],"mode":"heads"}),
            Err("layer"),
        ),
        (
            Operation::Trace,
            json!({"cases":[case.clone()],"mode":"heads","layer":3}),
            Ok(json!({"cases":[case.clone()],"mode":"heads","layer":3})),
        ),
        (
            Operation::Trace,
            json!({"cases":[case.clone()],"mode":"neurons"}),
            Err("layers or heads"),
        ),
        (
            Operation::Generate,
            json!({"cases":[{"messages":[{"role":"user","content":"q"}]}],"max_tokens":64,"tail":10,"experiment":"x"}),
            Ok(
                json!({"cases":[{"messages":[{"role":"user","content":"q"}]}],"max_tokens":64,"tail":10}),
            ),
        ),
        (
            Operation::Generate,
            json!({"cases":[case.clone()]}),
            Err("must end with the user turn"),
        ),
        (
            Operation::Generate,
            json!({"cases":[{"messages":[{"role":"user","content":"q"}]}],"max_tokens":5000}),
            Err("max_tokens"),
        ),
        (
            Operation::Direction,
            json!({"positive":[case.clone()],"negative":[case.clone()],"name":"loop"}),
            Ok(
                json!({"positive":[case.clone()],"negative":[case.clone()],"site":"mlp","name":"loop"}),
            ),
        ),
        (
            Operation::Direction,
            json!({"positive":[case.clone()],"negative":[case.clone()],"name":"loop","site":"attn"}),
            Err("site"),
        ),
        (
            Operation::Direction,
            json!({"positive":[case.clone()],"negative":[case.clone()],"name":"../x"}),
            Err("name must be"),
        ),
        (
            Operation::Direction,
            json!({"positive":[case.clone()],"name":"stop","span":{"last":64,"before":"think_end"}}),
            Ok(
                json!({"positive":[case.clone()],"span":{"last":64,"before":"think_end"},"site":"mlp","name":"stop"}),
            ),
        ),
        (
            Operation::Direction,
            json!({"positive":[case.clone()],"name":"stop"}),
            Err("or a `span`"),
        ),
        (
            Operation::Direction,
            json!({"positive":[case.clone()],"name":"stop","span":{"last":0}}),
            Err("span needs"),
        ),
        (
            Operation::Direction,
            json!({"positive":[case.clone()],"name":"stop","span":{"last":4,"before":"start"}}),
            Err("before answer_end or think_end"),
        ),
        (
            Operation::Edit,
            json!({"name":"e2","method":"add","direction":"stop","layers":[3],"alpha":0.1}),
            Ok(json!({"method":"add","name":"e2","direction":"stop","layers":[3],"alpha":0.1})),
        ),
        (
            Operation::Edit,
            json!({"name":"e2","method":"add","direction":"stop","layers":[3],"columns":8}),
            Err("columns applies only"),
        ),
        (
            Operation::Edit,
            json!({"name":"e1","direction":"loop","layers":[3,4],"columns":32,"alpha":0.5}),
            Ok(
                json!({"method":"project_out","name":"e1","direction":"loop","layers":[3,4],"columns":32,"alpha":0.5}),
            ),
        ),
        (
            Operation::Edit,
            json!({"name":"e1","direction":"loop","layers":[3,3]}),
            Err("distinct"),
        ),
        (
            Operation::Edit,
            json!({"name":"e1","direction":"loop","layers":[3],"alpha":3.0}),
            Err("alpha"),
        ),
        (
            Operation::Edit,
            json!({"name":"s1","method":"scale","changes":[
                {"tensor":"model.layers.3.mlp.down_proj.weight","scale":0.5,"rows":[0,2],"columns":null}]}),
            Ok(json!({"name":"s1","method":"scale","changes":[
                {"tensor":"model.layers.3.mlp.down_proj.weight","scale":0.5,"rows":[0,2]}]})),
        ),
        (
            Operation::Edit,
            json!({"name":"s1","method":"scale","changes":[
                {"tensor":"a","scale":1.0},{"tensor":"a","scale":2.0}]}),
            Err("more than one change"),
        ),
        (
            Operation::Edit,
            json!({"name":"s1","method":"scale","changes":[{"tensor":"a","scale":9.0}]}),
            Err("scale"),
        ),
        (
            Operation::Edit,
            json!({"name":"s1","method":"scale","changes":[{"tensor":"a","scale":1.0,"rows":[-1]}]}),
            Err("non-negative"),
        ),
        (
            Operation::Edit,
            json!({"name":"s1","method":"scale"}),
            Err("changes"),
        ),
        (
            Operation::Edit,
            json!({"name":"s1","method":"rewrite","changes":[]}),
            Err("method must be"),
        ),
        (
            Operation::Edit,
            json!({"name":"s2","method":"scale","changes":[
                {"layer":14,"heads":[1,3],"scale":0.0},{"layer":14,"neurons":[5],"scale":0.5}]}),
            Ok(json!({"name":"s2","method":"scale","changes":[
                {"layer":14,"heads":[1,3],"scale":0.0},{"layer":14,"neurons":[5],"scale":0.5}]})),
        ),
        (
            Operation::Edit,
            json!({"name":"s2","method":"scale","changes":[{"layer":14,"heads":[1],"neurons":[2],"scale":0.0}]}),
            Err("exactly one of"),
        ),
        (
            Operation::Edit,
            json!({"name":"m1","method":"scale","changes":[
                {"layer":3,"experts":[7,151],"scale":0.5},{"layer":3,"shared_expert":true,"scale":0.0}]}),
            Ok(json!({"name":"m1","method":"scale","changes":[
                {"layer":3,"experts":[7,151],"scale":0.5},{"layer":3,"shared_expert":true,"scale":0.0}]})),
        ),
        (
            Operation::Edit,
            json!({"name":"m1","method":"scale","changes":[{"layer":3,"experts":[1],"shared_expert":true,"scale":0.0}]}),
            Err("exactly one of"),
        ),
        (
            Operation::Edit,
            json!({"name":"m1","method":"scale","changes":[{"layer":3,"shared_expert":false,"scale":0.0}]}),
            Err("shared_expert: true"),
        ),
        (
            Operation::Edit,
            json!({"name":"m1","method":"scale","changes":[{"layer":3,"experts":[],"scale":0.0}]}),
            Err("experts"),
        ),
        (
            Operation::Edit,
            json!({"name":"s3","method":"steering","bundle":"/b.json","data":"/d.jsonl","strength":2.0}),
            Ok(
                json!({"name":"s3","method":"steering","bundle":"/b.json","data":"/d.jsonl","strength":2.0}),
            ),
        ),
        (
            Operation::Edit,
            json!({"name":"s3","method":"steering","bundle":"b.json","data":"/d.jsonl","strength":2.0}),
            Err("absolute"),
        ),
        (
            Operation::Edit,
            json!({"name":"s3","method":"steering","bundle":"/b.json","data":"/d.jsonl","strength":0.0}),
            Err("strength"),
        ),
        (
            Operation::Edit,
            json!({"name":"s2","method":"scale","allow_noisy":"yes","changes":[{"tensor":"a","scale":1.0}]}),
            Err("allow_noisy"),
        ),
        (
            Operation::Try,
            json!({"cases":[case.clone()],"neutral":[case.clone()],"doses":[0.5,1.0],
                   "method":"scale","changes":[{"tensor":"a","scale":0.0}],"experiment":"x"}),
            Ok(
                json!({"cases":[case.clone()],"neutral":[case.clone()],"doses":[0.5,1.0],
                   "method":"scale","changes":[{"tensor":"a","scale":0.0}]}),
            ),
        ),
        (
            Operation::Try,
            json!({"cases":[case.clone()],"doses":[3.0],"method":"scale","changes":[{"tensor":"a","scale":0.0}]}),
            Err("doses"),
        ),
        (
            Operation::Try,
            json!({"cases":[{"messages":[{"role":"user","content":"q"}]}],"method":"scale","changes":[{"tensor":"a","scale":0.0}]}),
            Err("assistant"),
        ),
        (
            Operation::Attribute,
            json!({"cases":[case.clone()],"wanted":[case.clone()],"top":5,"experiment":"x"}),
            Ok(json!({"cases":[case.clone()],"wanted":[case.clone()],"top":5})),
        ),
        (
            Operation::Attribute,
            json!({"cases":[case.clone()],"neutral":[case.clone()],"focus":"repeats","explain":false}),
            Ok(
                json!({"cases":[case.clone()],"neutral":[case.clone()],"focus":"repeats","explain":false}),
            ),
        ),
        (
            Operation::Attribute,
            json!({"cases":[case.clone()],"focus":"loops"}),
            Err("focus"),
        ),
        (
            Operation::Attribute,
            json!({"cases":[case.clone()],"top":500}),
            Err("top"),
        ),
        (
            Operation::DiagnoseLoop,
            json!({"prompt_tokens":[1,2],"generated_tokens":[3,4,5],"window":128,"top":10,"compare_kv_bits":4,"attribute":false}),
            Ok(
                json!({"prompt_tokens":[1,2],"generated_tokens":[3,4,5],"window":128,"top":10,"compare_kv_bits":4,"attribute":false}),
            ),
        ),
        (
            Operation::DiagnoseLoop,
            json!({"messages":[{"role":"user","content":"q"}],"reply":"Wait, actually, wait"}),
            Ok(json!({"messages":[{"role":"user","content":"q"}],"reply":"Wait, actually, wait"})),
        ),
        (
            Operation::DiagnoseLoop,
            json!({"prompt_tokens":[1],"generated_tokens":[2]}),
            Err("generated_tokens"),
        ),
        (
            Operation::DiagnoseLoop,
            json!({"messages":[{"role":"user","content":"q"}],"reply":"Wait","compare_kv_bits":5}),
            Err("compare_kv_bits"),
        ),
        (
            Operation::DiagnoseLoop,
            json!({"messages":[{"role":"user","content":"q"}],"reply":"Wait","attribute":"no"}),
            Err("attribute"),
        ),
    ];
    for (op, input, expected) in cases {
        let actual = arguments(*op, input);
        match expected {
            Ok(value) => assert_eq!(&actual.unwrap(), value, "{op:?} {input}"),
            Err(text) => {
                let error = format!("{:#}", actual.unwrap_err());
                assert!(error.contains(text), "{op:?} {input}: {error}");
            }
        }
    }
}

#[test]
fn target_refuses_hosted_and_non_mlx_models() {
    let root = tempfile::tempdir().unwrap();
    let model = mlx_checkpoint(root.path());
    let mut config = config_for(root.path(), &model);
    assert_eq!(
        target(&config).unwrap(),
        std::fs::canonicalize(&model).unwrap()
    );

    config.provider = Some("openai".into());
    assert!(format!("{:#}", target(&config).unwrap_err()).contains("Dial-owned local MLX"));

    let gguf = root.path().join("model.gguf");
    let mut bytes = b"GGUF".to_vec();
    bytes.extend_from_slice(&[0; 60]);
    std::fs::write(&gguf, bytes).unwrap();
    let config = config_for(root.path(), &gguf);
    let error = format!("{:#}", target(&config).unwrap_err());
    assert!(
        error.contains("GGUF") || error.contains("no complete downloaded weights"),
        "{error}"
    );
}

#[test]
fn weights_model_lets_a_hosted_main_model_target_a_local_one() {
    let root = tempfile::tempdir().unwrap();
    let model = mlx_checkpoint(root.path());
    let mut config = config_for(root.path(), &model);
    config.model = "claude-opus-4-5".into();
    config.provider = Some("anthropic".into());
    assert!(format!("{:#}", target(&config).unwrap_err()).contains("weights.model"));

    config.weights.model = model.to_string_lossy().into_owned();
    assert_eq!(
        target(&config).unwrap(),
        std::fs::canonicalize(&model).unwrap()
    );
    assert_eq!(status(&config)["model"], json!(config.weights.model));

    // Promotion then replaces the weight target and leaves the hosted main model alone.
    let switch = edits::switch_for_tests(&config, "/edited");
    assert_eq!(switch.role, None);
    assert_eq!(switch.changes.len(), 1);
}

#[test]
fn bounded_caps_tensor_rows_but_keeps_aggregates() {
    let rows: Vec<Value> = (0..MAX_TENSOR_ROWS + 3)
        .map(|n| json!({"name": n}))
        .collect();
    let value = bounded(json!({"tensors": rows, "layers": [{"layer": 0}]}));
    assert_eq!(value["tensors"].as_array().unwrap().len(), MAX_TENSOR_ROWS);
    assert_eq!(value["tensors_total"], MAX_TENSOR_ROWS + 3);
    assert_eq!(value["tensors_truncated"], true);
    assert_eq!(value["layers"], json!([{"layer": 0}]));

    let small = bounded(json!({"tensors": [{"name": "a"}]}));
    assert!(small.get("tensors_truncated").is_none());
    // Results without tensor rows (activations, trace) gain no `tensors` key.
    assert!(bounded(json!({"heads": []})).get("tensors").is_none());
}

#[test]
fn bars_scale_to_the_largest_magnitude_and_mark_missing_values() {
    let rows = [
        json!({"layer": 0, "delta": 2.0}),
        json!({"layer": 1, "delta": -1.0}),
        json!({"layer": 2, "delta": null}),
    ];
    let lines = bars(&rows, "layer", "delta", 4);
    assert_eq!(lines[0], "   0  ████ 2.0000");
    assert_eq!(lines[1], "   1 -██·· -1.0000");
    assert_eq!(lines[2], "   2  n/a");
}

#[test]
fn render_summarises_each_operation() {
    let layers = json!([{"layer": 0, "params": 10, "norm": 1.5, "score": 0.2, "delta": 0.1}]);
    let cases = [
        (
            json!({"op":"map","model_id":"m","architecture":{"model_type":"qwen3","layers":1},"totals":{"tensors":3},"layers":layers}),
            "Parameters per layer",
        ),
        (
            json!({"op":"stats","model_id":"m","layers":layers}),
            "Weight norm per layer",
        ),
        (
            json!({"op":"activations","model_id":"m","pairs":8,"suggested_layer":0,"layers":layers}),
            "suggested layer 0",
        ),
        (
            json!({"op":"trace","model_id":"m","mode":"layers","baseline_loss":1.0,"layers":layers}),
            "layer is skipped",
        ),
        (
            json!({"op":"trace","model_id":"m","mode":"heads","layer":4,"heads":[{"head":0,"delta":0.3}]}),
            "Layer 4 heads",
        ),
        (
            json!({"op":"analyze","model_id":"m","layer_count":1,"probes":6,"baseline_loss":2.0,
                   "summary":{"most_important_layers":[0],"least_important_layers":[0],
                              "heads_by_role":{"induction":1},
                              "induction_heads":[{"layer":0,"head":1,"induction":0.7}]},
                   "layers":[{"layer":0,"importance":1.5}]}),
            "induction head: layer 0 head 1",
        ),
        (
            json!({"op":"analyze","model_id":"m","layer_count":1,"probes":24,"baseline_loss":2.0,
                   "findings":["Layers 0 matter most."],
                   "summary":{"most_important_layers":[0],"least_important_layers":[0],
                              "answer_forms_at":{"code":0}},
                   "layers":[{"layer":0,"importance":1.5,"attention_type":"sliding","specialty":"code",
                              "lens":{"agreement":0.5},
                              "experts":{"unused":3,"specialists":[{"expert":7,"category":"code","lift":3.0}]},
                              "structure":{"down":{"effective_rank":0.25},"up":{"effective_rank":0.5}}}]}),
            "  - Layers 0 matter most.",
        ),
        (
            json!({"op":"analyze","model_id":"m","summary":{
                       "explanations":[{"kind":"expert","layer":4,"expert":30,"explanation":"Spanish words",
                                        "explanation_score":0.89,"control_score":0.44}]},
                   "layers":[{"layer":4,"importance":0.5,
                              "writes":{"promotes":[{"token":" de","share":0.3},{"token":"la","share":0.2}]},
                              "linear_attention":{"memory":{"median_half_life":12.4}}}]}),
            "   4 writes \" de\" \"la\" · memory half-life 12 tokens",
        ),
        (
            json!({"op":"analyze","model_id":"m","summary":{
                       "checked_parts":[{"kind":"expert","layer":4,"expert":30,"explanation":"Spanish words",
                                         "explanation_score":0.62,"control_score":0.1,"confirmed":false,
                                         "checks":{"causal":true,"replicated":false,"category":null},
                                         "causal":{"effect":0.25,"control_effect":0.01,"texts":14,"z":4.2}}]},
                   "layers":[]}),
            "  layer 4 expert 30: \"Spanish words\" · unconfirmed (replicated failed; category untested: too few texts) · removal moves the output 0.2500 nats where it fires vs 0.0100 for an equally active part (14 held-out texts, z 4.2) · explanation 0.62 vs neutral 0.10",
        ),
        (
            json!({"op":"analyze","model_id":"m","summary":{},
                   "layers":[{"layer":0,"importance":1.5,"attention_type":"sliding","specialty":"code",
                              "lens":{"agreement":0.5},
                              "experts":{"unused":3,"specialists":[{"expert":7,"category":"code","lift":3.0}]},
                              "structure":{"down":{"effective_rank":0.25},"up":{"effective_rank":0.5}}}]}),
            "   0 sliding attention · serves code · lens 50% · experts e7 code ×3.0 · 3 experts unused · lowest rank down 25%",
        ),
        (
            json!({"op":"analyze","model_id":"m","summary":{},"layers":[],"explainer":"anthropic/x"}),
            "Explanations written and rated by anthropic/x; the analyzed model did every measurement.",
        ),
        (
            json!({"op":"direction","model_id":"m","positive":4,"negative":null,"site":"mlp",
                   "span":{"last":64,"before":"think_end"},"suggested_layers":[3,5],"layers":[]}),
            "4 positive conversations, the span against the rest of each answer · last 64 tokens before think_end",
        ),
        (
            json!({"op":"evaluate","model_id":"m","edit":"e","passed":false,"wins":6,"losses":0,"ties":2,
                   "cases":8,"p_value":0.03,"base":{},"edited":{},
                   "lengths":{"tokens":{"mean":-120.0,"low":-180.0,"high":-60.0},"thinking_tokens":null},
                   "control":{"wins":1,"losses":1,"ties":6,"beaten":false,
                              "lengths":{"tokens":{"mean":-5.0,"low":-20.0,"high":10.0}}}}),
            "Mean answer tokens, edit − base: -120.0 (95% CI -180.0 to -60.0) · edit − control: -5.0 (95% CI -20.0 to +10.0)\nAgainst a norm-matched random edit: 1 wins, 1 losses, 6 ties · the direction did no better",
        ),
        (
            json!({"op":"evaluate","model_id":"m","edit":"e","passed":true,"base":{},"edited":{},
                   "control_unavailable":"a scale edit has no measured direction to randomize"}),
            "No random control: a scale edit has no measured direction to randomize",
        ),
    ];
    for (value, expected) in cases {
        let text = render(&value);
        assert!(text.starts_with("Weights "), "{text}");
        assert!(text.contains(expected), "{text}");
    }
}

#[cfg(unix)]
#[test]
fn run_sends_a_validated_request_and_stores_the_latest_result() {
    let root = tempfile::tempdir().unwrap();
    let model = mlx_checkpoint(root.path());
    let config = config_for(root.path(), &model);
    let seen = root.path().join("request.json");
    std::fs::write(
        &config.worker,
        format!(
            r#"
import json,sys
from pathlib import Path
r=json.load(sys.stdin)
Path({seen:?}).write_text(json.dumps(r))
Path(r['progress']).write_text(json.dumps({{'phase':'reading','completed':1,'total':2}}))
print(json.dumps({{'op':'stats','model':r['model'],'model_id':'fixture','prefix':r.get('prefix',''),'layers':[{{'layer':0,'norm':1.0}}]}}))
"#,
            seen = seen.to_str().unwrap()
        ),
    )
    .unwrap();
    let cancel = AtomicBool::new(false);
    let value = run(
        &config,
        None,
        Operation::Stats,
        &json!({"prefix": "model.layers.0", "ignored": "secret prompt"}),
        None,
        &cancel,
    )
    .unwrap();
    let request: Value = serde_json::from_str(&std::fs::read_to_string(&seen).unwrap()).unwrap();
    assert_eq!(request["op"], "weights_stats");
    assert_eq!(request["prefix"], "model.layers.0");
    assert_eq!(
        request["model"],
        std::fs::canonicalize(&model).unwrap().to_str().unwrap()
    );
    assert!(request.get("ignored").is_none());
    assert!(value["created_at"].as_u64().is_some());

    assert_eq!(
        latest(&config, Operation::Stats).unwrap(),
        Some(value.clone())
    );
    assert_eq!(latest(&config, Operation::Trace).unwrap(), None);
    let status = status(&config);
    assert_eq!(status["stats"], value);
    assert!(status["map"].is_null());
    assert!(
        status["progress"].is_null(),
        "finished jobs leave no progress"
    );
    assert!(status["target"]["path"].is_string());
}

#[test]
fn dashboard_serves_the_page_and_stored_status_only() {
    let root = tempfile::tempdir().unwrap();
    let model = mlx_checkpoint(root.path());
    let config = config_for(root.path(), &model);
    let (status, kind, body) = dashboard::route(&config, "/");
    assert_eq!((status, kind), ("200 OK", crate::stats::server::HTML));
    assert!(body.contains("Dial weights"));
    let (status, _, body) = dashboard::route(&config, "/api/status?x=1");
    assert_eq!(status, "200 OK");
    let value: Value = serde_json::from_str(&body).unwrap();
    assert!(value["target"]["path"].is_string() && value["map"].is_null());
    assert_eq!(dashboard::route(&config, "/api/run").0, "404 Not Found");
    // The shared Host gate still applies in front of these routes.
    let forged = "GET /api/status HTTP/1.1\r\nHost: evil.example\r\n\r\n";
    let answer =
        crate::stats::server::answer(4100, forged, |target| dashboard::route(&config, target));
    assert_eq!(answer.0, "403 Forbidden");
}

#[test]
fn tool_is_registered_only_when_listed_and_status_needs_no_approval() {
    use crate::tools::integrations::ext::Registry;
    let root = tempfile::tempdir().unwrap();
    let model = mlx_checkpoint(root.path());
    let mut config = config_for(root.path(), &model);
    assert!(!Registry::standard(&config, tool::tools(&config)).contains(tool::TOOL));
    config.integrations.push(tool::TOOL.into());
    assert!(Registry::standard(&config, tool::tools(&config)).contains(tool::TOOL));

    let tool = &tool::tools(&config)[0];
    assert_eq!(tool.schema()["function"]["name"], tool::TOOL);
    assert!(!tool.needs_approval(&json!({"operation":"status"})));
    for op in Operation::ALL {
        assert!(
            tool.needs_approval(&json!({"operation": op.name()})),
            "{op:?}"
        );
        assert!(!tool.may_modify_workspace(&json!({"operation": op.name()})));
    }
    let cancel = AtomicBool::new(false);
    let text = tool::execute(&config, &json!({"operation":"status"}), &cancel).unwrap();
    assert!(text.contains("No results yet"), "{text}");
    let error = tool::execute(&config, &json!({"operation":"rewrite"}), &cancel).unwrap_err();
    assert!(format!("{error:#}").contains("unknown weights operation"));
    // Weight edits are charged to an experiment; the tool cannot run one without it.
    let error = tool::execute(
        &config,
        &json!({"operation":"generate","cases":[{"messages":[{"role":"user","content":"q"}]}]}),
        &cancel,
    )
    .unwrap_err();
    assert!(
        format!("{error:#}").contains("belong to an experiment"),
        "{error:#}"
    );
    // Promotion and revert stay with the user: the tool cannot request them.
    let operations = &tool.schema()["function"]["parameters"]["properties"]["operation"]["enum"];
    assert!(
        operations
            .as_array()
            .is_some_and(|ops| ops.contains(&json!("edit")))
    );
    for refused in ["promote", "revert"] {
        assert!(
            !operations.as_array().unwrap().contains(&json!(refused)),
            "{operations}"
        );
    }
}

#[test]
fn tool_results_cap_tensor_rows_and_keep_the_stored_total() {
    let rows: Vec<Value> = (0..tool::TOOL_TENSOR_ROWS + 5)
        .map(|n| json!({"name": n}))
        .collect();
    let value =
        tool::compact(json!({"tensors": rows, "tensors_total": 9000, "layers": [{"layer": 0}]}));
    assert_eq!(
        value["tensors"].as_array().unwrap().len(),
        tool::TOOL_TENSOR_ROWS
    );
    assert_eq!(value["tensors_total"], 9000);
    assert_eq!(value["tensors_truncated"], true);
    assert_eq!(value["layers"], json!([{"layer": 0}]));
    let small = tool::compact(json!({"tensors": [{"name": "a"}]}));
    assert!(small.get("tensors_truncated").is_none());
}

#[test]
fn render_status_reports_target_progress_and_results() {
    let status = json!({"target":{"path":"/m"}, "progress":{"phase":"measuring tensors","completed":2,"total":9},
        "map":null, "stats":{"op":"stats","model_id":"m","layers":[{"layer":0,"norm":1.0}]}, "activations":null, "trace":null});
    let text = render_status(&status);
    assert!(
        text.contains("Model: /m") && text.contains("Running: measuring tensors 2/9"),
        "{text}"
    );
    assert!(text.contains("Weight norm per layer"), "{text}");
    let none =
        render_status(&json!({"target":{"unsupported":"GGUF models are not supported yet"}}));
    assert!(
        none.contains("Unsupported model: GGUF") && none.contains("No results yet"),
        "{none}"
    );
}

#[test]
fn improvement_prompt_carries_the_goal_and_keeps_promotion_with_the_user() {
    let prompt = improvement_prompt("  stop endless repetition in long lists ");
    assert!(prompt.contains("stop endless repetition in long lists"));
    assert!(!prompt.contains("{goal}"));
    for step in [
        "`attribute`",
        "`try`",
        "`evaluate`",
        "/weights promote NAME",
    ] {
        assert!(prompt.contains(step), "playbook lacks {step}");
    }
}
