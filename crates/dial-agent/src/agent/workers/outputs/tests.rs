use super::*;

fn register(ledger: &Outputs, job: &str, inputs: &[&str]) {
    ledger
        .register(
            job,
            &inputs.iter().map(|key| (*key).into()).collect::<Vec<_>>(),
            None,
        )
        .unwrap();
}

fn publish(ledger: &Outputs, job: &str, name: &str, data: Value) -> Result<Value, String> {
    ledger.call(job, &json!({"publish": name, "data": data}))
}

fn consume(ledger: &Outputs, job: &str, reference: &str) -> Result<Value, String> {
    ledger.call(job, &json!({"consume": reference}))
}

#[test]
fn validates_keys_and_requires_an_earlier_tracked_source() {
    for inputs in [
        json!(null),
        json!({"task-1/spec": true}),
        json!([1]),
        json!(["task-0/spec"]),
        json!(["task-01/spec"]),
        json!(["task-1/"]),
        json!(["task-1/spec/detail"]),
        json!(["task-1/spec@1"]),
        json!(["task-1/café"]),
        json!(["task-1/spec", "task-1/spec"]),
        json!([
            "task-1/a", "task-1/b", "task-1/c", "task-1/d", "task-1/e", "task-1/f", "task-1/g",
            "task-1/h", "task-1/i"
        ]),
    ] {
        assert!(
            validate_inputs(&json!({"inputs": inputs})).is_err(),
            "accepted {inputs}"
        );
    }
    assert!(validate_inputs(&json!({})).unwrap().is_empty());
    assert_eq!(
        validate_inputs(&json!({"inputs": ["task-9/repro_2-A", "task-1/spec"]})).unwrap(),
        ["task-9/repro_2-A", "task-1/spec"]
    );

    let ledger = Outputs::default();
    register(&ledger, "task-1", &[]);
    for input in ["task-2/self", "task-3/future"] {
        assert!(ledger.register("task-2", &[input.into()], None).is_err());
    }
    assert_eq!(ledger.status("task-2"), Value::Null);
    register(&ledger, "task-2", &["task-1/spec"]);
}

#[test]
fn published_drafts_start_consumers_but_do_not_implicitly_pin() {
    let ledger = Outputs::default();
    register(&ledger, "task-1", &[]);
    register(&ledger, "task-2", &["task-1/spec"]);
    register(&ledger, "task-3", &[]);
    assert_eq!(
        ledger.readiness("task-2"),
        Readiness::Waiting(vec!["task-1/spec".into()])
    );
    assert_eq!(ledger.status("task-2")["waiting"], json!(["task-1/spec"]));
    assert!(ledger.updates("task-2").is_empty());

    let payload = json!({"summary": "private contents"});
    assert_eq!(
        publish(&ledger.clone(), "task-1", "spec", payload.clone()).unwrap()["ref"],
        "task-1/spec@1"
    );
    assert_eq!(ledger.readiness("task-2"), Readiness::Ready);
    assert_eq!(
        ledger.status("task-2")["unconsumed"],
        json!(["task-1/spec"])
    );
    let updates = ledger.updates("task-2");
    assert_eq!(updates.len(), 1);
    assert!(updates[0].contains("task-1/spec@1"));
    assert!(!updates[0].contains("private contents"));
    assert!(ledger.updates("task-2").is_empty());
    assert!(ledger.updates("task-3").is_empty());

    assert_eq!(
        consume(&ledger, PARENT, "task-1/spec").unwrap()["data"],
        payload
    );
    assert!(consume(&ledger, "task-3", "task-1/spec").is_err());
    assert!(publish(&ledger, PARENT, "spec", Value::Null).is_err());
    assert!(ledger.lock_current("task-2").is_err());
    assert!(publish(&ledger, "task-2", "review", Value::Null).is_err());
    let consumed = consume(&ledger, "task-2", "task-1/spec").unwrap();
    assert_eq!(consumed["ref"], "task-1/spec@1");
    assert_eq!(consumed["data"], payload);
    assert_eq!(consumed["historical"], false);
    assert!(ledger.lock_current("task-2").is_ok());
    assert_eq!(
        publish(&ledger, "task-2", "review", Value::Null).unwrap()["inputs"],
        json!(["task-1/spec@1"])
    );
    assert_eq!(
        ledger.status("task-2")["outputs"],
        json!(["task-2/review@1"])
    );
}

#[test]
fn revising_an_ancestor_invalidates_intermediate_outputs_and_downstream_pins() {
    let ledger = Outputs::default();
    register(&ledger, "task-1", &[]);
    register(&ledger, "task-2", &["task-1/spec"]);
    register(&ledger, "task-3", &["task-2/review"]);
    publish(&ledger, "task-1", "spec", json!(1)).unwrap();
    consume(&ledger, "task-2", "task-1/spec").unwrap();
    publish(&ledger, "task-2", "review", json!("first")).unwrap();
    consume(&ledger, "task-3", "task-2/review").unwrap();
    ledger.updates("task-2");
    ledger.updates("task-3");
    assert!(ledger.lock_current("task-3").is_ok());

    publish(&ledger, "task-1", "spec", json!(2)).unwrap();
    let updates = ledger.updates("task-2");
    assert_eq!(updates.len(), 1);
    assert!(updates[0].contains("task-1/spec@1") && updates[0].contains("task-1/spec@2"));
    assert_eq!(ledger.updates("task-3").len(), 1);
    assert_eq!(ledger.status("task-2")["outputs"], json!([]));
    assert_eq!(ledger.status("task-3")["stale"], json!(["task-2/review"]));
    assert_eq!(
        ledger.readiness("task-3"),
        Readiness::Waiting(vec!["task-2/review".into()])
    );
    assert!(ledger.lock_current("task-2").is_err());
    assert!(ledger.lock_current("task-3").is_err());
    assert!(publish(&ledger, "task-2", "review", json!("stale")).is_err());

    let refreshed = consume(&ledger, "task-2", "task-1/spec@2").unwrap();
    assert_eq!(refreshed["prior_ref"], "task-1/spec@1");
    assert!(
        ledger.lock_current("task-3").is_err(),
        "reconsuming an ancestor does not update an existing output"
    );
    publish(&ledger, "task-2", "review", json!("second")).unwrap();
    assert_eq!(ledger.readiness("task-3"), Readiness::Ready);
    assert!(
        ledger.lock_current("task-3").is_err(),
        "the newer revision does not silently rebind the pin"
    );
    assert_eq!(
        consume(&ledger, "task-3", "task-2/review").unwrap()["prior_ref"],
        "task-2/review@1"
    );
    assert!(ledger.lock_current("task-3").is_ok());
}

#[test]
fn historical_reads_are_exact_immutable_and_do_not_rebind() {
    let ledger = Outputs::default();
    register(&ledger, "task-1", &[]);
    register(&ledger, "task-2", &["task-1/spec"]);
    register(&ledger, "task-3", &[]);
    for number in 1..=5 {
        publish(&ledger, "task-1", "spec", json!(number)).unwrap();
    }
    assert!(consume(&ledger, PARENT, "task-1/spec@1").is_err());
    assert!(consume(&ledger, PARENT, "task-1/spec@6").is_err());
    assert!(consume(&ledger, "task-3", "task-1/spec@2").is_err());
    for reader in [PARENT, "task-2"] {
        let history = consume(&ledger, reader, "task-1/spec@2").unwrap();
        assert_eq!(history["ref"], "task-1/spec@2");
        assert_eq!(history["data"], 2);
        assert_eq!(history["historical"], true);
    }
    assert!(ledger.lock_current("task-2").is_err());
    let latest = consume(&ledger, "task-2", "task-1/spec").unwrap();
    assert_eq!(latest["ref"], "task-1/spec@5");
    assert!(latest.get("prior_ref").is_none());
    consume(&ledger, "task-2", "task-1/spec@2").unwrap();
    assert!(ledger.lock_current("task-2").is_ok());
}

#[test]
fn settlement_and_eviction_block_unrecoverable_inputs_without_reusing_refs() {
    let ledger = Outputs::default();
    register(&ledger, "task-1", &[]);
    register(&ledger, "task-2", &["task-1/spec"]);
    register(&ledger, "task-3", &["task-1/missing"]);
    register(&ledger, "task-4", &["task-2/review"]);
    publish(&ledger, "task-1", "spec", json!(1)).unwrap();
    consume(&ledger, "task-2", "task-1/spec").unwrap();
    publish(&ledger, "task-2", "review", json!(1)).unwrap();
    ledger.finish("task-1", true);
    assert!(publish(&ledger, "task-1", "spec", json!(2)).is_err());
    assert!(consume(&ledger, PARENT, "task-1/spec").is_ok());
    assert!(
        matches!(ledger.readiness("task-3"), Readiness::Blocked(reason) if reason.contains("task-1/missing"))
    );
    assert_eq!(ledger.status("task-3")["stale"], json!(["task-1/missing"]));
    assert_eq!(
        ledger.status("task-3")["blocked"],
        json!(["task-1/missing"])
    );
    ledger.finish("task-2", false);
    assert!(ledger.lock_current("task-2").is_err());
    assert!(matches!(ledger.readiness("task-4"), Readiness::Blocked(_)));
    assert!(consume(&ledger, PARENT, "task-2/review").is_err());
    assert_eq!(
        consume(&ledger, PARENT, "task-2/review@1").unwrap()["historical"],
        true
    );
    ledger.discard("task-1");
    assert_eq!(ledger.status("task-1"), Value::Null);
    assert!(ledger.register("task-1", &[], None).is_err());
    assert!(
        ledger
            .register("task-5", &["task-1/spec".into()], None)
            .is_err()
    );
    assert!(consume(&ledger, PARENT, "task-1/spec@1").is_err());
}

#[test]
fn revocation_closes_detached_worker_and_inspector_handles() {
    let ledger = Outputs::default();
    register(&ledger, "task-1", &[]);
    publish(&ledger, "task-1", "spec", json!(1)).unwrap();
    let detached = ledger.clone();
    assert!(detached.lock_current("task-1").is_ok());
    ledger.revoke();
    assert!(detached.lock_current("task-1").is_err());
    assert!(publish(&detached, "task-1", "spec", json!(2)).is_err());
    assert!(consume(&detached, PARENT, "task-1/spec@1").is_err());
    assert!(detached.register("task-2", &[], None).is_err());
}

#[test]
fn oversized_and_ambiguous_publications_do_not_spend_revisions() {
    let ledger = Outputs::default();
    register(&ledger, "task-1", &[]);
    for invalid in [
        json!({"publish": "spec"}),
        json!({"publish": "spec", "data": null, "consume": "task-1/spec"}),
        json!({"publish": "a/b", "data": null}),
        json!({"publish": "spec", "data": "x".repeat(8191)}),
    ] {
        assert!(ledger.call("task-1", &invalid).is_err());
    }
    let deeply_nested = (0..130).fold(Value::Null, |value, _| Value::Array(vec![value]));
    assert!(publish(&ledger, "task-1", "spec", deeply_nested).is_err());
    assert_eq!(
        publish(&ledger, "task-1", "spec", json!("x".repeat(8190))).unwrap()["ref"],
        "task-1/spec@1"
    );
}

#[test]
fn pipeline_reserves_a_bounded_result_even_when_other_names_are_full() {
    let ledger = Outputs::default();
    ledger.register_step("task-1", &[]).unwrap();
    for index in 1..MAX_NAMES {
        publish(&ledger, "task-1", &format!("draft{index}"), json!(index)).unwrap();
    }
    assert!(publish(&ledger, "task-1", "extra", json!(null)).is_err());
    let receipt = ledger
        .finish_step("task-1", &json!({"result":"\u{1}".repeat(MAX_DATA_BYTES)}))
        .unwrap();
    let output = consume(&ledger, PARENT, receipt["ref"].as_str().unwrap()).unwrap();
    assert_eq!(output["data"]["truncated"], true);
    assert!(publish(&ledger, "task-1", "draft1", json!(false)).is_err());
    register(&ledger, "task-2", &[]);
    publish(&ledger, "task-2", "result", json!(true)).unwrap();
}
