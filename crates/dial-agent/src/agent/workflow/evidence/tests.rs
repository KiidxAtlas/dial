use super::*;
#[test]
fn warm_history_keeps_canonical_calls_and_recall_without_pruning() {
    let mut history = vec![json!({"role":"user","content":"question","dial_recall":"notes"})];
    for i in 0..48 {
        history.push(json!({"role":"assistant","tool_calls":[{"id":i.to_string(),"function":{"name":"grep","arguments":{"pattern":"abc"}}}]}));
        history.push(json!({"role":"tool","tool_call_id":i.to_string(),"content":"abc".repeat(4096),"dial_evidence":{"artifact":"artifact://abc","is_error":false}}));
    }
    let mut expected = history.clone();
    expected[0] = json!({"role":"user","content":"notes\n\nquestion"});
    for message in &mut expected {
        crate::llm::messages::canonicalize(message);
    }
    let policy = Policy {
        warm_tokens: 0,
        supersede_reads: false,
        ..Policy::calm()
    };
    let start = std::time::Instant::now();
    for _ in 0..10 {
        let mut view = history.clone();
        project(&mut view, &mut Supersession::default(), &policy);
        assert_eq!(view, expected);
    }
    eprintln!("10 warm projections: {:?}", start.elapsed());
}

#[test]
fn preserves_mutations_and_replaces_only_superseded_read() {
    let mut m = vec![
        obs("1", &"old".repeat(100), "a:1-5"),
        json!({"role":"tool","tool_call_id":"2","content":"changed file"}),
        obs("3", "new", "a:1-5"),
    ];
    project(&mut m, &mut Supersession::default(), &Policy::calm());
    assert!(m[0]["content"].as_str().unwrap().contains("Superseded"));
    assert_eq!(m[1]["content"], "changed file");
    assert_eq!(m[2]["content"], "new");
}
fn obs(id: &str, text: &str, key: &str) -> Value {
    json!({"role":"tool","tool_call_id":id,"content":text,"dial_evidence":{"observation":key,"artifact":format!("artifact://{id}")}})
}
#[test]
fn a_placeholder_never_changes_after_it_is_written() {
    // A moving "newer result at message N" pointer would rewrite every older placeholder on each re-read and
    // invalidate the provider's prompt-prefix cache from the oldest one onward.
    let mut memo = Supersession::default();
    let mut first = vec![
        obs("1", &"v1".repeat(100), "k"),
        obs("2", &"v2".repeat(100), "k"),
    ];
    project(&mut first, &mut memo, &Policy::calm());
    let mut later = vec![
        obs("1", &"v1".repeat(100), "k"),
        obs("2", &"v2".repeat(100), "k"),
        json!({"role":"assistant","content":"x"}),
        obs("3", "v3", "k"),
    ];
    project(&mut later, &mut memo, &Policy::calm());
    assert_eq!(first[0]["content"], later[0]["content"]);
    assert!(
        later[1]["content"]
            .as_str()
            .unwrap()
            .starts_with("[Superseded")
    );
}
#[test]
fn a_read_far_behind_a_large_warm_suffix_stays_until_context_pressure() {
    let big = "x".repeat(40_000);
    let conversation = || {
        vec![
            obs("1", &"old".repeat(100), "k"),
            json!({"role":"assistant","content":big.clone()}),
            obs("2", "new", "k"),
        ]
    };
    let mut memo = Supersession::default();
    let policy = |pressure| Policy {
        warm_tokens: 1_000,
        pressure,
        protect_tokens: usize::MAX,
        supersede_reads: true,
        drop_useless: true,
    };
    let mut calm = conversation();
    project(&mut calm, &mut memo, &policy(false));
    assert_eq!(
        calm[0]["content"],
        "old".repeat(100),
        "superseding would invalidate ~10k cached tokens for little saving"
    );
    let mut pressed = conversation();
    project(&mut pressed, &mut memo, &policy(true));
    assert!(
        pressed[0]["content"]
            .as_str()
            .unwrap()
            .contains("Superseded")
    );
    // And once superseded it must not flip back when pressure eases.
    let mut eased = conversation();
    project(&mut eased, &mut memo, &policy(false));
    assert!(eased[0]["content"].as_str().unwrap().contains("Superseded"));
}
#[test]
fn recall_is_folded_into_its_own_user_message_not_inserted_before_the_conversation() {
    let mut m = vec![
        json!({"role":"user","content":"question","dial_recall":"NOTE: fact"}),
        json!({"role":"assistant","content":"a"}),
        json!({"role":"user","content":"later"}),
    ];
    project(&mut m, &mut Supersession::default(), &Policy::calm());
    assert_eq!(m.len(), 3);
    assert_eq!(m[0]["content"], "NOTE: fact\n\nquestion");
    assert!(m[0].get("dial_recall").is_none());
    assert_eq!(m[2]["content"], "later");
}
fn exchange(id: &str, tool: &str, size: usize) -> Vec<Value> {
    vec![
        json!({"role":"assistant","content":"","tool_calls":[{"id":id,"function":{"name":tool,"arguments":"{}"}}]}),
        json!({"role":"tool","tool_call_id":id,"content":"y".repeat(size),"dial_evidence":{"artifact":format!("artifact://{id}")}}),
    ]
}
fn history() -> Vec<Value> {
    let mut m = vec![json!({"role":"user","content":"task"})];
    for (id, tool, size) in [
        // 10k estimated tokens: on its own enough to clear the prune batch threshold.
        ("old-grep", "grep", 40_000),
        ("old-edit", "edit", 20_000),
        ("old-small", "grep", 400),
        ("old-bash", "bash", 20_000),
        ("new-read", "read", 20_000),
    ] {
        m.extend(exchange(id, tool, size));
    }
    m
}
fn content<'a>(m: &'a [Value], id: &str) -> &'a str {
    m.iter().find(|x| x["tool_call_id"] == id).unwrap()["content"]
        .as_str()
        .unwrap()
}
#[test]
fn pressure_drops_old_large_observations_but_never_edits_small_results_or_the_recent_tail() {
    let mut m = history();
    let policy = Policy {
        warm_tokens: 0,
        pressure: true,
        protect_tokens: 4_000,
        supersede_reads: true,
        drop_useless: true,
    };
    project(&mut m, &mut Supersession::default(), &policy);
    assert!(
        content(&m, "old-grep").starts_with("[Older grep result omitted")
            && content(&m, "old-grep").contains("artifact://old-grep")
            && content(&m, "old-grep").contains("40000 bytes")
    );
    assert_eq!(
        content(&m, "old-bash").len(),
        20_000,
        "shell output may be mutation or verification evidence"
    );
    assert_eq!(
        content(&m, "old-edit").len(),
        20_000,
        "a mutation's evidence stays verbatim"
    );
    assert_eq!(
        content(&m, "old-small").len(),
        400,
        "too small to be worth a placeholder"
    );
    assert_eq!(
        content(&m, "new-read").len(),
        20_000,
        "the newest results are inside the protected tail"
    );
}
#[test]
fn pressure_preserves_error_diagnostics_and_artifactless_results() {
    let mut m = exchange("failed", "grep", 20_000);
    m[1]["dial_evidence"]["is_error"] = json!(true);
    m.extend(exchange("unretained", "read", 20_000));
    m[3].as_object_mut().unwrap().remove("dial_evidence");
    m.push(json!({"role":"user","content":"tail"}));
    project(
        &mut m,
        &mut Supersession::default(),
        &Policy {
            warm_tokens: 0,
            pressure: true,
            protect_tokens: 0,
            supersede_reads: true,
            drop_useless: true,
        },
    );
    assert_eq!(content(&m, "failed").len(), 20_000);
    assert_eq!(content(&m, "unretained").len(), 20_000);
}

#[test]
fn pressure_drops_old_bounded_investigation_results_but_keeps_stateful_ones() {
    let mut m = vec![json!({"role":"user","content":"task"})];
    for (id, tool) in [
        ("old-data", "data"),
        ("old-trace", "runtime_inspect"),
        ("old-research", "research"),
    ] {
        m.extend(exchange(id, tool, 40_000));
    }
    m.extend(exchange("new-read", "read", 20_000));
    project(
        &mut m,
        &mut Supersession::default(),
        &Policy {
            warm_tokens: 0,
            pressure: true,
            protect_tokens: 4_000,
            supersede_reads: true,
            drop_useless: true,
        },
    );
    assert!(content(&m, "old-data").starts_with("[Older data result omitted"));
    assert!(content(&m, "old-trace").starts_with("[Older runtime_inspect result omitted"));
    assert_eq!(
        content(&m, "old-research").len(),
        40_000,
        "tools that record state keep their results verbatim"
    );
}

#[test]
fn nothing_is_dropped_without_pressure() {
    let mut m = history();
    project(
        &mut m,
        &mut Supersession::default(),
        &Policy {
            warm_tokens: 0,
            pressure: false,
            protect_tokens: 4_000,
            supersede_reads: true,
            drop_useless: true,
        },
    );
    assert!(
        m.iter()
            .filter(|x| x["role"] == "tool")
            .all(|x| !x["content"].as_str().unwrap().starts_with("[Older"))
    );
}
#[test]
fn a_dropped_result_stays_dropped_and_byte_identical_after_pressure_eases() {
    let mut memo = Supersession::default();
    let mut pressed = history();
    project(
        &mut pressed,
        &mut memo,
        &Policy {
            warm_tokens: 0,
            pressure: true,
            protect_tokens: 4_000,
            supersede_reads: true,
            drop_useless: true,
        },
    );
    let mut eased = history();
    project(
        &mut eased,
        &mut memo,
        &Policy {
            warm_tokens: 0,
            pressure: false,
            protect_tokens: 4_000,
            supersede_reads: true,
            drop_useless: true,
        },
    );
    assert_eq!(
        content(&pressed, "old-grep"),
        content(&eased, "old-grep"),
        "flipping back would rewrite the cached prefix"
    );
}
#[test]
fn small_prunes_wait_until_together_they_free_a_whole_batch() {
    // Each candidate is 5k estimated tokens, below PRUNE_BATCH_MIN_TOKENS. Pruning one per step
    // as it crossed the protected tail would rewrite the cached prefix on nearly every step.
    let policy = Policy {
        warm_tokens: 0,
        pressure: true,
        protect_tokens: 4_000,
        supersede_reads: true,
        drop_useless: true,
    };
    let mut memo = Supersession::default();
    let mut m = vec![json!({"role":"user","content":"task"})];
    m.extend(exchange("a", "grep", 20_000));
    m.extend(exchange("tail", "read", 20_000));
    let mut first = m.clone();
    project(&mut first, &mut memo, &policy);
    assert_eq!(
        content(&first, "a").len(),
        20_000,
        "one 5k candidate is held until the batch is worth a cache break"
    );

    let mut m = vec![json!({"role":"user","content":"task"})];
    m.extend(exchange("a", "grep", 20_000));
    m.extend(exchange("b", "grep", 20_000));
    m.extend(exchange("tail", "read", 20_000));
    project(&mut m, &mut memo, &policy);
    assert!(content(&m, "a").starts_with("[Older grep result omitted"));
    assert!(content(&m, "b").starts_with("[Older grep result omitted"));
    assert_eq!(
        content(&m, "tail").len(),
        20_000,
        "the protected tail is never part of a batch"
    );
}
#[test]
fn a_dropped_read_that_is_later_repeated_keeps_its_first_placeholder() {
    let mut memo = Supersession::default();
    let mut m = vec![json!({"role":"user","content":"task"})];
    // Large enough (10k estimated tokens) to be pruned as its own batch.
    let mut first = exchange("r1", "read", 40_000);
    first[1]["dial_evidence"]["observation"] = json!("k");
    m.extend(first);
    m.extend(exchange("pad", "grep", 30_000));
    project(
        &mut m.clone(),
        &mut memo,
        &Policy {
            warm_tokens: 0,
            pressure: true,
            protect_tokens: 6_000,
            supersede_reads: true,
            drop_useless: true,
        },
    );
    let before = m.clone();
    let mut projected = before.clone();
    project(
        &mut projected,
        &mut memo,
        &Policy {
            warm_tokens: 0,
            pressure: false,
            protect_tokens: 6_000,
            supersede_reads: true,
            drop_useless: true,
        },
    );
    let first_placeholder = content(&projected, "r1").to_owned();
    assert!(first_placeholder.starts_with("[Older read result omitted"));
    let mut again = before;
    let mut repeat = exchange("r2", "read", 20_000);
    repeat[1]["dial_evidence"]["observation"] = json!("k");
    again.extend(repeat);
    project(
        &mut again,
        &mut memo,
        &Policy {
            warm_tokens: 0,
            pressure: false,
            protect_tokens: 6_000,
            supersede_reads: true,
            drop_useless: true,
        },
    );
    assert_eq!(
        content(&again, "r1"),
        first_placeholder,
        "the repeat must not turn the placeholder into a different one"
    );
}
#[test]
fn default_pressure_reduces_only_superseded_observations_with_before_after_sizes() {
    let mut m = vec![json!({"role":"user","content":"task"})];
    let mut err = exchange("err", "read", 40_000);
    err[1]["dial_evidence"]["observation"] = json!("k");
    err[1]["dial_evidence"]["is_error"] = json!(true);
    m.extend(err);
    let mut stale = exchange("stale", "read", 40_000);
    stale[1]["dial_evidence"]["observation"] = json!("k");
    m.extend(stale);
    m.extend(exchange("edit", "edit", 20_000));
    let mut latest = exchange("latest", "read", 40_000);
    latest[1]["dial_evidence"]["observation"] = json!("k");
    m.extend(latest);
    m.extend(exchange("tail", "grep", 20_000));
    fn bytes(m: &[Value]) -> usize {
        m.iter()
            .map(|x| x["content"].as_str().map_or(0, str::len))
            .sum()
    }
    let policy = |pressure| Policy {
        warm_tokens: 0,
        pressure,
        protect_tokens: 4_000,
        supersede_reads: false,
        drop_useless: false,
    };
    let before = bytes(&m);
    let mut calm = m.clone();
    project(&mut calm, &mut Supersession::default(), &policy(false));
    assert_eq!(bytes(&calm), before, "calm requests keep every result");
    project(&mut m, &mut Supersession::default(), &policy(true));
    let after = bytes(&m);
    eprintln!("superseded observations under pressure: {before} -> {after} bytes");
    assert!(after < before);
    assert!(content(&m, "stale").starts_with("[Older read result omitted"));
    assert!(content(&m, "stale").contains("artifact://stale"));
    assert_eq!(
        content(&m, "latest").len(),
        40_000,
        "the newest copy stays in full"
    );
    assert_eq!(content(&m, "err").len(), 40_000, "failures stay verbatim");
    assert_eq!(content(&m, "edit").len(), 20_000, "mutations stay verbatim");
    assert_eq!(
        content(&m, "tail").len(),
        20_000,
        "the protected tail stays verbatim"
    );
}
#[test]
fn repeated_errors_never_supersede_success_or_lose_diagnostics() {
    for failed in [0, 1] {
        let mut messages = exchange("old", "read", 40_000);
        messages.extend(exchange("new", "read", 20_000));
        messages[1]["dial_evidence"]["observation"] = json!("same-range");
        messages[3]["dial_evidence"]["observation"] = json!("same-range");
        messages[1 + failed * 2]["dial_evidence"]["is_error"] = json!(true);
        let before = messages.clone();
        project(
            &mut messages,
            &mut Supersession::default(),
            &Policy {
                pressure: true,
                protect_tokens: 0,
                warm_tokens: 0,
                supersede_reads: true,
                drop_useless: false,
            },
        );
        for id in ["old", "new"] {
            assert!(
                content(&messages, id) == content(&before, id),
                "{id} diagnostics changed"
            );
        }
    }
}

#[test]
fn structured_or_image_suffixes_do_not_look_like_an_empty_warm_prefix() {
    for suffix in [
        json!({"role":"user","content":[{"type":"text","text":"x".repeat(40_000)}]}),
        json!({"role":"user","content":"inspect this", "dial_images":[{"path":"fixture.png"}]}),
        json!({"role":"assistant","content":"", "dial_provider_content":[{"type":"thinking","thinking":"x".repeat(40_000)}]}),
    ] {
        let mut messages = vec![
            obs("old", "original source", "k"),
            suffix,
            obs("new", "updated source", "k"),
        ];
        project(
            &mut messages,
            &mut Supersession::default(),
            &Policy {
                warm_tokens: 1_000,
                pressure: false,
                protect_tokens: usize::MAX,
                supersede_reads: true,
                drop_useless: true,
            },
        );
        assert_eq!(
            messages[0]["content"], "original source",
            "Do not invalidate a large cached suffix outside pressure"
        );
    }
}

#[test]
fn exact_successful_search_repeats_shrink_without_touching_history_or_pairing() {
    let mut original = exchange("old", "grep", 8_000);
    original[1]["dial_evidence"]["is_error"] = json!(false);
    original[1]["dial_file_handles"] = json!({"f7":"src/main.rs"});
    original.push(json!({"role":"user","content":"Keep these active instructions"}));
    original.extend(exchange("new", "grep", 8_000));
    original[4]["dial_evidence"]["is_error"] = json!(false);
    let history = original.clone();
    let mut memo = Supersession::default();
    project(&mut original, &mut memo, &Policy::calm());
    assert!(content(&original, "old").starts_with("[Superseded observation"));
    assert_eq!(content(&original, "new").len(), 8_000);
    assert!(
        !memo.holds_full("old"),
        "omitted reads cannot supply edit witnesses"
    );
    assert!(memo.holds_full("new"));
    assert_eq!(original.len(), history.len());
    for i in [0, 2, 3, 4] {
        assert_eq!(
            original[i],
            crate::llm::messages::canonical(&history[i]),
            "nonredundant message {i}"
        );
    }
    assert_eq!(original[1]["tool_call_id"], history[1]["tool_call_id"]);
    assert!(
        original[1].get("dial_file_handles").is_none(),
        "private mappings must not leak to the model"
    );
    assert_eq!(history[1]["dial_file_handles"], json!({"f7":"src/main.rs"}));
    assert_eq!(
        content(&history, "old").len(),
        8_000,
        "stored evidence remains full"
    );
    let mut later = history.clone();
    later.push(json!({"role":"assistant","content":"x".repeat(60_000)}));
    project(
        &mut later,
        &mut memo,
        &Policy {
            warm_tokens: 0,
            ..Policy::calm()
        },
    );
    assert_eq!(
        original[1], later[1],
        "memoized replacement stays byte-identical"
    );
}

#[test]
fn exact_repeats_require_the_same_call_payload_and_positive_success() {
    for case in [
        "arguments",
        "content",
        "error",
        "unknown",
        "missing_status",
        "image",
        "provider_content",
        "missing_artifact",
        "mutation",
        "unpaired",
    ] {
        let tool = if case == "mutation" { "edit" } else { "grep" };
        let mut messages = exchange("old", tool, 8_000);
        messages.extend(exchange("new", tool, 8_000));
        messages[1]["dial_evidence"]["is_error"] = json!(false);
        messages[3]["dial_evidence"]["is_error"] = json!(false);
        match case {
            "arguments" => {
                messages[2]["tool_calls"][0]["function"]["arguments"] =
                    json!("{\"pattern\":\"different\"}")
            }
            "content" => messages[3]["content"] = json!("different output"),
            "error" => messages[3]["dial_evidence"]["is_error"] = json!(true),
            "unknown" => messages[3]["dial_effects"] = json!("unknown"),
            "missing_status" => {
                messages[3]["dial_evidence"]
                    .as_object_mut()
                    .unwrap()
                    .remove("is_error");
            }
            "image" => messages[3]["dial_images"] = json!([{ "path":"image.png" }]),
            "provider_content" => messages[3]["dial_provider_content"] = json!([]),
            "missing_artifact" => {
                messages[3]["dial_evidence"]
                    .as_object_mut()
                    .unwrap()
                    .remove("artifact");
            }
            "unpaired" => messages[2]["tool_calls"] = json!([]),
            _ => {}
        }
        let before = messages.clone();
        let expected: Vec<_> = before.iter().map(crate::llm::messages::canonical).collect();
        for policy in [
            Policy::calm(),
            Policy {
                pressure: true,
                warm_tokens: 0,
                supersede_reads: false,
                drop_useless: false,
                ..Policy::calm()
            },
        ] {
            let mut projected = before.clone();
            project(&mut projected, &mut Supersession::default(), &policy);
            assert_eq!(projected, expected, "must not infer redundancy for {case}");
        }
    }
}

#[test]
fn pressure_keeps_lsp_mutations_unknown_actions_and_uncertain_execution() {
    for action in [
        "rename",
        "rename_file",
        "code_action_apply",
        "execute_command",
        "request",
        "reload",
        "future_action",
        "hover",
    ] {
        let mut messages = exchange("lsp", "lsp", 40_000);
        messages[0]["tool_calls"][0]["function"]["arguments"] =
            json!({"action":action}).to_string().into();
        messages.push(json!({"role":"user","content":"tail"}));
        project(
            &mut messages,
            &mut Supersession::default(),
            &Policy {
                pressure: true,
                protect_tokens: 0,
                ..Policy::calm()
            },
        );
        assert_eq!(
            content(&messages, "lsp").starts_with("[Older"),
            action == "hover",
            "action {action}"
        );
    }
    for (field, value) in [
        ("dial_effects", json!("unknown")),
        ("dial_execution", json!({"effects":"unknown"})),
        ("dial_execution_status", json!("timeout")),
        ("dial_execution", json!({"status":"aborted"})),
    ] {
        let mut messages = exchange("old", "read", 40_000);
        messages[1][field] = value;
        messages[1]["dial_evidence"]["observation"] = json!("same");
        messages.extend(exchange("new", "read", 40_000));
        messages[3]["dial_evidence"]["observation"] = json!("same");
        let old = messages[1].clone();
        project(
            &mut messages,
            &mut Supersession::default(),
            &Policy {
                pressure: true,
                protect_tokens: 0,
                ..Policy::calm()
            },
        );
        assert_eq!(
            messages[1],
            crate::llm::messages::canonical(&old),
            "uncertain execution in {field} stays full"
        );
    }
}

#[test]
fn exact_repeat_filter_respects_cache_policy_and_leaves_small_results_alone() {
    for case in ["small", "cold", "disabled", "pressure"] {
        let size = if case == "small" { 40 } else { 8_000 };
        let mut messages = exchange("old", "grep", size);
        messages.extend(exchange("new", "grep", size));
        messages[1]["dial_evidence"]["is_error"] = json!(false);
        messages[3]["dial_evidence"]["is_error"] = json!(false);
        let mut memo = Supersession::default();
        project(
            &mut messages,
            &mut memo,
            &Policy {
                warm_tokens: if case == "small" { 10_000 } else { 0 },
                pressure: case == "pressure",
                supersede_reads: case != "disabled",
                ..Policy::calm()
            },
        );
        assert_eq!(
            content(&messages, "old").starts_with("[Superseded"),
            case == "pressure",
            "exact duplicate policy for {case}"
        );
        assert!(memo.holds_full("new"));
    }
}

#[test]
fn default_pressure_consolidates_exact_duplicates_below_prune_batch() {
    let mut messages = exchange("old", "grep", 8_000);
    messages.extend(exchange("new", "grep", 8_000));
    messages[1]["dial_evidence"]["is_error"] = json!(false);
    messages[3]["dial_evidence"]["is_error"] = json!(false);
    let original = messages.clone();
    let mut memo = Supersession::default();
    let policy = Policy {
        pressure: true,
        warm_tokens: 0,
        supersede_reads: false,
        drop_useless: false,
        ..Policy::calm()
    };
    project(&mut messages, &mut memo, &policy);
    assert!(content(&messages, "old").len() < 8_000);
    assert_eq!(content(&messages, "new"), content(&original, "new"));
    assert!(!memo.holds_full("old"));
    let mut eased = original.clone();
    project(
        &mut eased,
        &mut memo,
        &Policy {
            pressure: false,
            ..policy
        },
    );
    assert_eq!(messages, eased, "replacement must stay cache-stable");
    assert_eq!(content(&original, "old").len(), 8_000);
}

#[test]
fn supersession_never_expands_small_text_observations() {
    for images in [None, Some(json!([]))] {
        let mut messages = vec![obs("old", "ok", "same"), obs("new", "ok", "same")];
        if let Some(images) = images {
            messages[0]["dial_images"] = images;
        }
        let before = messages.clone();
        let mut memo = Supersession::default();
        project(&mut messages, &mut memo, &Policy::calm());
        let expected: Vec<_> = before.iter().map(crate::llm::messages::canonical).collect();
        assert_eq!(messages, expected);
        assert!(memo.holds_full("old"));
    }
}
#[test]
fn unique_observations_are_elided_only_when_drop_useless_is_opted_in() {
    let policy = |drop_useless| Policy {
        warm_tokens: 0,
        pressure: true,
        protect_tokens: 4_000,
        supersede_reads: true,
        drop_useless,
    };
    let mut off = history();
    project(&mut off, &mut Supersession::default(), &policy(false));
    assert_eq!(
        content(&off, "old-grep").len(),
        40_000,
        "a unique result stays verbatim without the opt-in"
    );
    assert_eq!(
        reclaimable_tokens(&history(), &Supersession::default(), &policy(false)),
        0,
        "no opt-in means no claimed savings"
    );
    assert!(reclaimable_tokens(&history(), &Supersession::default(), &policy(true)) > 0);
}
#[test]
fn opted_in_pruning_never_elides_skill_mutation_failure_or_unknown_effect_results() {
    let mut m = vec![json!({"role":"user","content":"task"})];
    m.extend(exchange("skill", "skill", 40_000));
    m.extend(exchange("edit", "edit", 40_000));
    m.extend(exchange("bash", "bash", 40_000));
    let mut failed = exchange("failed", "grep", 40_000);
    failed[1]["dial_evidence"]["is_error"] = json!(true);
    m.extend(failed);
    let mut unknown = exchange("unknown", "grep", 40_000);
    unknown[1]["dial_effects"] = json!("unknown");
    m.extend(unknown);
    m.push(json!({"role":"user","content":"tail"}));
    let before = m.clone();
    project(
        &mut m,
        &mut Supersession::default(),
        &Policy {
            warm_tokens: 0,
            pressure: true,
            protect_tokens: 0,
            supersede_reads: true,
            drop_useless: true,
        },
    );
    for id in ["skill", "edit", "bash", "failed", "unknown"] {
        assert_eq!(
            content(&m, id),
            content(&before, id),
            "{id} must stay verbatim"
        );
    }
}
#[test]
fn opted_in_savings_are_net_stable_and_do_not_mutate_inputs() {
    let policy = Policy {
        warm_tokens: 0,
        pressure: true,
        protect_tokens: 4_000,
        supersede_reads: true,
        drop_useless: true,
    };
    let memo = Supersession::default();
    let saved = reclaimable_tokens(&history(), &memo, &policy);
    let raw = history();
    let base: usize = raw
        .iter()
        .map(|m| estimate(&crate::llm::messages::canonical(m)))
        .sum();
    let mut projected = history();
    project(&mut projected, &mut memo.clone(), &policy);
    let after: usize = projected.iter().map(estimate).sum();
    assert_eq!(saved, base - after, "the figure is the real net reduction");
    assert!(
        memo.holds_full("old-grep"),
        "the probe leaves the memo untouched"
    );
    assert_eq!(
        reclaimable_tokens(&history(), &memo, &policy),
        saved,
        "repeated probes over the same history agree"
    );
    let mut again = history();
    project(&mut again, &mut Supersession::default(), &policy);
    assert_eq!(projected, again, "repeated projections are byte-identical");
}
fn long_pointer(mut message: Value, len: usize) -> Value {
    message["dial_evidence"]["artifact"] = json!(format!("artifact://{}", "a".repeat(len)));
    message
}
fn pressured() -> Policy {
    Policy {
        warm_tokens: 0,
        pressure: true,
        protect_tokens: 4_000,
        supersede_reads: true,
        drop_useless: true,
    }
}
#[test]
fn a_pointer_larger_than_the_result_is_never_pruned_or_batched() {
    // Gross 40k-byte results would clear the batch by size alone, but each placeholder is larger than the
    // original, so applying it would expand the request.
    let ids = ["big-a", "big-b", "big-c"];
    let mut m = vec![json!({"role":"user","content":"task"})];
    for id in ids {
        m.extend(exchange(id, "grep", 40_000));
        let last = m.len() - 1;
        m[last] = long_pointer(m[last].clone(), 45_000);
    }
    m.extend(exchange("tail", "read", 20_000));
    let before = m.clone();
    assert_eq!(
        reclaimable_tokens(&m, &Supersession::default(), &pressured()),
        0,
        "no net saving is claimed"
    );
    let mut projected = m.clone();
    let mut memo = Supersession::default();
    project(&mut projected, &mut memo, &pressured());
    for id in ids {
        assert_eq!(
            content(&projected, id),
            content(&before, id),
            "{id} must stay verbatim"
        );
        assert!(memo.holds_full(id), "{id} is not recorded as pruned");
    }
    let mut again = before.clone();
    project(&mut again, &mut Supersession::default(), &pressured());
    assert_eq!(projected, again, "repeated projections are byte-identical");
}
#[test]
fn a_batch_is_credited_only_by_its_net_saving_not_its_gross_size() {
    // Each 40k-byte result is about 10k gross tokens, but its 30k-byte pointer leaves only about 2.5k net.
    // Two of them (5k net) stay below PRUNE_BATCH_MIN_TOKENS; four (10k net) clear it.
    for (count, pruned) in [(2usize, false), (4, true)] {
        let mut m = vec![json!({"role":"user","content":"task"})];
        for n in 0..count {
            m.extend(exchange(&format!("big-{n}"), "grep", 40_000));
            let last = m.len() - 1;
            m[last] = long_pointer(m[last].clone(), 30_000);
        }
        m.extend(exchange("tail", "read", 20_000));
        project(&mut m, &mut Supersession::default(), &pressured());
        for n in 0..count {
            let id = format!("big-{n}");
            assert_eq!(
                content(&m, &id).starts_with("[Older grep result omitted"),
                pruned,
                "{count} candidates, {id}"
            );
        }
    }
}
#[test]
fn inline_large_observations_without_artifacts_are_pruned_under_pressure() {
    let mut m = vec![json!({"role":"user","content":"task"})];
    for id in ["inline-grep", "inline-edit"] {
        let tool = if id == "inline-grep" { "grep" } else { "edit" };
        m.push(json!({
            "role": "assistant",
            "content": "",
            "tool_calls": [{"id": id, "type": "function", "function": {"name": tool, "arguments": "{}"}}]
        }));
        m.push(json!({
            "role": "tool",
            "tool_call_id": id,
            "content": "x".repeat(40_000),
            "dial_evidence": {"is_error": false},
        }));
    }
    m.extend(exchange("tail", "read", 20_000));
    project(&mut m, &mut Supersession::default(), &pressured());
    assert_eq!(
        content(&m, "inline-grep"),
        prune_rerun_pointer("grep", 40_000),
        "large inline read-only observations should prune with a re-run placeholder"
    );
    assert_eq!(
        content(&m, "inline-edit").len(),
        40_000,
        "mutating tool results must never be pruned"
    );
}
#[test]
fn summarizer_input_points_large_old_observations_to_their_artifacts_without_pressure() {
    let m = history();
    let view = summarizer_view(&m);
    assert_eq!(view.len(), m.len(), "the view keeps every message in place");
    assert_eq!(
        content(&view, "old-grep"),
        prune_pointer("grep", 40_000, "artifact://old-grep"),
        "a large old observation folds to the same pointer pressure pruning writes"
    );
    assert_eq!(
        content(&view, "old-bash").len(),
        20_000,
        "shell output stays verbatim"
    );
    assert_eq!(
        content(&view, "old-edit").len(),
        20_000,
        "mutations stay verbatim"
    );
    assert_eq!(
        content(&view, "old-small").len(),
        400,
        "small results stay verbatim"
    );
    assert_eq!(
        content(&view, "new-read"),
        prune_pointer("read", 20_000, "artifact://new-read"),
        "callers pass only the span being folded, so no protected tail is consulted here"
    );
    assert_eq!(
        summarizer_view(&m),
        view,
        "the same history yields the same input"
    );
    assert_eq!(m, history(), "the stored history is not mutated");
}
#[test]
fn summarizer_input_keeps_failed_and_artifactless_observations_verbatim() {
    let mut m = exchange("failed", "grep", 20_000);
    m[1]["dial_evidence"]["is_error"] = json!(true);
    m.extend(exchange("unretained", "read", 20_000));
    m[3].as_object_mut().unwrap().remove("dial_evidence");
    let view = summarizer_view(&m);
    assert_eq!(
        content(&view, "failed").len(),
        20_000,
        "diagnostics are never replaced"
    );
    assert_eq!(
        content(&view, "unretained").len(),
        20_000,
        "no artifact, no pointer"
    );
}

#[test]
fn summarizer_view_preserves_compact_file_and_range_locations_for_reads_and_searches() {
    let read_body = format!(
        "[src/alpha.rs#1A2B]\n[Source raw SHA256:{}]\n{}\n[src/beta.rs#3C4D]\n[Source raw SHA256:{}]\n{}",
        "a".repeat(64),
        (10..=140)
            .map(|n| format!("{n}:let value_{n} = \"{}\";\n", "x".repeat(40)))
            .collect::<String>(),
        "b".repeat(64),
        (50..=90)
            .map(|n| format!("{n}:fn helper_{n}() {{ /* {} */ }}\n", "y".repeat(40)))
            .collect::<String>(),
    );
    let grep_body = (1..=120)
        .map(|n| {
            let file = if n <= 80 {
                "src/engine.rs"
            } else {
                "@f4(src/dispatch.rs)"
            };
            format!("{file}:{n}:matched line {}\n", "z".repeat(40))
        })
        .collect::<String>();
    let mut m = vec![json!({"role":"user","content":"task"})];
    m.push(json!({"role":"assistant","content":"","tool_calls":[{"id":"r1","function":{"name":"read","arguments":"{}"}}]}));
    m.push(json!({"role":"tool","tool_call_id":"r1","content":read_body,"dial_evidence":{"artifact":"artifact://r1"}}));
    m.push(json!({"role":"assistant","content":"","tool_calls":[{"id":"g1","function":{"name":"grep","arguments":"{}"}}]}));
    m.push(json!({"role":"tool","tool_call_id":"g1","content":grep_body,"dial_evidence":{"artifact":"artifact://g1"}}));

    let view = summarizer_view(&m);
    let r1 = content(&view, "r1");
    assert!(
        r1.contains("Locations: src/alpha.rs:10-140, src/beta.rs:50-90."),
        "{r1}"
    );
    assert!(r1.contains("artifact://r1"), "{r1}");
    let g1 = content(&view, "g1");
    assert!(
        g1.contains("Locations: src/engine.rs (80), src/dispatch.rs (40)."),
        "{g1}"
    );
    assert!(g1.contains("artifact://g1"), "{g1}");
}

#[test]
fn summarizer_adds_only_dense_turn_local_match_locations_in_spare_space() {
    let mut history = vec![json!({"role":"user","content":"investigate reconnect timeout"})];
    history.extend(exchange("hits", "grep", 10_000));
    history[2]["content"] = json!(format!(
        "{}a.rs:2:verbose reconnect timeout details\na.rs:3:reconnect_timeout\na.rs-4-reconnect timeout\na.rs:5:timeout timeout\n",
        "a.rs:1:unrelated\n".repeat(800)
    ));
    let view = summarizer_view(&history);
    let hint = content(&view, "hits");
    assert!(hint.contains("a.rs (804); query match: a.rs:3"), "{hint}");
    assert!(hint.contains("artifact://hits") && !hint.contains("reconnect_timeout"));
    history.insert(1, json!({"role":"user","content":"timeout"}));
    assert!(!content(&summarizer_view(&history), "hits").contains("query match"));
}

#[test]
fn location_queries_keep_short_identifiers_and_both_ends_of_requests() {
    let request = format!("OAuth API {} 用户 登录", "context ".repeat(100));
    let query = LineQuery::new(&request);
    for row in ["oauth_api", "用户:登录", "API 登录"] {
        assert!(query.score(row).is_some(), "{row}");
    }
    assert!(query.score("api API api").is_none());
    assert!(query.score("api 1234").is_none());
    assert!(
        query
            .score(&format!("{}oauth_api", " ".repeat(4096)))
            .is_none()
    );
    let distinct = (0..200).map(|i| format!("term{i} ")).collect::<String>();
    assert!(LineQuery::new(&distinct).score("term0 term199").is_some());
}

#[test]
fn shadow_groups_are_bounded_contiguous_and_do_not_displace_diagnostics() {
    let noise = "🦀 unrelated\n".repeat(500);
    let group = "pending\npayment_retry\naccepted\n";
    let log = format!("{noise}{group}{noise}");
    let request = "Payment Retry";
    assert_eq!(shadow_preview(request, &log, 4096), Some(group));
    let already_visible = format!("payment retry scheduled\n{log}");
    assert!(shadow_preview(request, &already_visible, 4096).is_none());
    assert!(shadow_preview(request, &log, log.len()).is_none());
    assert!(shadow_preview("retry retry", &log, 4096).is_none());
    let error = log.replace("accepted", "error: declined");
    assert!(shadow_preview(request, &error, 4096).is_none());
    let wide = log.replace("pending", &"x".repeat(600));
    assert!(shadow_preview(request, &wide, 4096).is_none());
    assert!(shadow_preview(request, &wide, 8192).is_some());
}

#[test]
fn shadow_sizing_falls_back_before_trimming_task_evidence() {
    let limit = 4096;
    let group = "pending\npayment_retry\naccepted\n";
    let request = "payment retry ledger";
    // Baseline head ends at 1365; tail starts at 5461. Put a single
    // task term at either edge, not enough to outscore the middle hit.
    for (at, expected) in [
        (100, Some(limit - group.len() - 32 - limit / 8)),
        (1250, Some(limit - group.len() - 32)),
        (5650, Some(limit - group.len() - 32)),
        (1350, None),
        (5470, None),
    ] {
        let mut text = "x\n".repeat(4096);
        text.replace_range(4000..4000 + group.len(), group);
        text.replace_range(at..at + 7, "ledger ");
        assert_eq!(
            shadow_preview_plan(request, &text, limit),
            expected.map(|budget| (group, budget)),
            "term at {at}"
        );
        text.replace_range(at..at + 6, "error:");
        assert!(shadow_preview(request, &text, limit).is_none());
    }
}

/// Replay real test discovery output with known target rows. This is an offline
/// lookup proxy, not a claim about which evidence a model would have needed.
#[test]
#[ignore = "set DIAL_TEST_LIST to cargo test -p dial-agent --lib -- --list output"]
fn preview_discovery_replay() {
    let raw = std::fs::read_to_string(std::env::var("DIAL_TEST_LIST").unwrap()).unwrap();
    let rows: Vec<_> = raw.lines().filter(|s| s.ends_with(": test")).collect();
    assert!(rows.len() >= 500);
    for limit in [4096, 8192, 16384] {
        let mut trials = 0;
        let mut baseline = 0;
        let mut lost = 0;
        let mut recovered = 0;
        let mut candidates = 0;
        let mut bytes = 0;
        let mut saved = 0;
        let mut downsized = 0;
        for batch in rows.as_chunks::<400>().0 {
            let text = batch.join("\n");
            let shown = crate::agent::safety::guard::clip_evidence(&text, limit);
            for target in batch.iter().step_by(19) {
                let name = target
                    .trim_end_matches(": test")
                    .rsplit("::")
                    .next()
                    .unwrap();
                let request = name.replace('_', " ");
                trials += 1;
                let visible = shown.contains(target);
                baseline += usize::from(visible);
                if let Some((group, budget)) = shadow_preview_plan(&request, &text, limit) {
                    assert!(text.contains(group) && group.len() <= limit / 8);
                    candidates += 1;
                    bytes += group.len();
                    // Pay for the group and separators out of the same head/tail
                    // budget. Count losses too, even when a candidate looks good.
                    let reduced = crate::agent::safety::guard::clip_evidence(&text, budget);
                    assert!(reduced.len() + group.len() + 2 <= shown.len());
                    saved += shown.len() - reduced.len() - group.len() - 2;
                    downsized += usize::from(budget < limit - group.len() - 32);
                    let found =
                        reduced.contains(target) || group.lines().any(|line| line == *target);
                    recovered += usize::from(!visible && found);
                    lost += usize::from(visible && !found);
                }
            }
        }
        eprintln!(
            "limit={limit} trials={trials} baseline={baseline} proposed={candidates} extra_targets={recovered} lost={lost} group_bytes={bytes} downsized={downsized} preview_bytes_saved={saved}"
        );
        assert!(recovered > lost && recovered + baseline <= trials);
    }
}

#[test]
fn partial_reuse_keeps_each_visible_witness() {
    let messages = [
        json!({"role":"tool","content":"[Rows 1-6 already visible in earlier]\n7:more"}),
        json!({"role":"tool","content":"[Read reuse] a:1-2 (call left), b:1-2 (call right) already visible."}),
        json!({"role":"tool","content":"[Unchanged read] Fresh read succeeded; same rows in still-visible tool call a, b. Reuse them."}),
    ];
    let anchors = read_reuse_anchors(&messages, &Supersession::default());
    for id in ["earlier", "left", "right", "a", "b"] {
        assert!(anchors.contains(id), "missing {id}: {anchors:?}");
    }
}

#[test]
fn read_reuse_and_delta_pointers_protect_their_referenced_anchors() {
    let filler = "z".repeat(6_000);
    let mut messages = vec![
        json!({"role":"assistant","tool_calls":[{"id":"call_1","function":{"name":"read","arguments":"{\"path\":\"a.rs\"}"}}]}),
        json!({"role":"tool","tool_call_id":"call_1","content":"line\n".repeat(1_200),"dial_evidence":{"artifact":"artifact://1","is_error":false,"observation":"read:a.rs"}}),
        json!({"role":"assistant","tool_calls":[{"id":"call_2","function":{"name":"read","arguments":"{\"path\":\"b.rs\"}"}}]}),
        json!({"role":"tool","tool_call_id":"call_2","content":"line\n".repeat(1_200),"dial_evidence":{"artifact":"artifact://2","is_error":false,"observation":"read:b.rs"}}),
        json!({"role":"assistant","tool_calls":[{"id":"call_3","function":{"name":"read","arguments":"{\"path\":\"a.rs\"}"}}]}),
        json!({"role":"tool","tool_call_id":"call_3","content":"[Unchanged read] Source SHA-256 revalidated; requested rows are already in visible tool call(s) call_1. No native read executed; reuse that evidence.","dial_evidence":{"artifact":"artifact://3","is_error":false,"observation":"read:a.rs"}}),
        json!({"role":"assistant","tool_calls":[{"id":"call_4","function":{"name":"read","arguments":"{\"path\":\"b.rs\"}"}}]}),
        json!({"role":"tool","tool_call_id":"call_4","content":"[Read delta] b.rs changed since revision abcdef012345…; current lines 1-10 (call call_2) are unchanged and still visible there, so only the changed lines are sent. Current tag: [b.rs#1]. Pass `fresh: true` for every row.","dial_evidence":{"artifact":"artifact://4","is_error":false}}),
    ];
    for i in 5..16 {
        let id = format!("call_{i}");
        let args = json!({"path": format!("other_{i}.rs")}).to_string();
        messages.push(json!({"role":"assistant","tool_calls":[{"id":id,"function":{"name":"read","arguments":args}}]}));
        messages.push(json!({"role":"tool","tool_call_id":id,"content":filler.clone(),"dial_evidence":{"artifact":format!("artifact://{i}"),"is_error":false}}));
    }
    let policy = Policy {
        warm_tokens: 0,
        pressure: true,
        protect_tokens: 1_000,
        supersede_reads: true,
        drop_useless: true,
    };
    let mut memo = Supersession::default();
    project(&mut messages, &mut memo, &policy);
    assert!(
        !messages[1]["content"].as_str().unwrap().starts_with('['),
        "call_1 referenced by [Unchanged read] must stay visible: {}",
        messages[1]["content"]
    );
    assert!(
        !messages[3]["content"].as_str().unwrap().starts_with('['),
        "call_2 referenced by [Read delta] must stay visible: {}",
        messages[3]["content"]
    );
    assert!(
        messages[9]["content"]
            .as_str()
            .unwrap()
            .starts_with("[Older "),
        "unrelated old observations still prune under pressure"
    );
}
