use super::*;
use serde_json::json;

#[test]
fn computer_chain_step_wraps_a_lone_options_object() {
    let mut args = json!({"chain": [
        {"method": "click", "args": {"x": 1, "y": 2}},
        {"method": "press", "args": ["Enter"]},
    ]});
    assert!(normalize_public("computer", &json!({}), &mut args));
    assert_eq!(args["chain"][0]["args"], json!([{"x": 1, "y": 2}]));
    assert_eq!(args["chain"][1]["args"], json!(["Enter"]));
}

#[test]
fn aliases_are_catalog_scoped_and_real_names_win() {
    let catalog = vec!["read".into(), "bash".into()];
    assert_eq!(canonical_name("functions.read_file", &catalog), "read");
    assert_eq!(canonical_name("shell", &catalog), "bash");
    assert_eq!(canonical_name("search_web", &catalog), "search_web");
    let catalog = vec!["shell".into(), "bash".into()];
    assert_eq!(canonical_name("shell", &catalog), "shell");
}

#[test]
fn search_actions_only_resolve_offered_backends() {
    let catalog = vec!["glob".into()];
    assert_eq!(canonical_name("search.paths", &catalog), "glob");
    assert_eq!(canonical_name("search.text", &catalog), "search.text");
    assert_eq!(canonical_name("search.text", &["grep".into()]), "grep");
}

#[test]
fn namespace_prefixes_call_indexes_and_case_resolve_to_one_offered_tool() {
    let catalog = vec!["read".into(), "web_fetch".into(), "Mixed_Tool".into()];
    for (given, want) in [
        ("default_api.read", "read"),
        ("functions.read:0", "read"),
        ("tools.read", "read"),
        ("read:12", "read"),
        (" READ ", "read"),
        ("web-fetch", "web_fetch"),
        ("functions/Web_Fetch:1", "web_fetch"),
        ("mixed_tool", "Mixed_Tool"),
        ("functions.read_file:0", "read"),
    ] {
        assert_eq!(canonical_name(given, &catalog), want, "{given}");
    }
}

#[test]
fn ambiguous_or_unknown_names_are_left_alone_and_exact_names_win() {
    // Two tools differ only by case: nothing is guessed.
    let catalog = vec!["Fetch".into(), "fetch_".into(), "FETCH".into()];
    assert_eq!(canonical_name("fetch", &catalog), "fetch");
    let catalog = vec!["read".into(), "Read".into()];
    assert_eq!(canonical_name("Read", &catalog), "Read");
    assert_eq!(canonical_name("read", &catalog), "read");
    // A colon that is not a numeric call index is not stripped.
    assert_eq!(canonical_name("read:x", &catalog), "read:x");
    assert_eq!(canonical_name("nothing", &catalog), "nothing");
}

#[test]
fn aliases_and_scalars_preserve_conflicts_and_bounds() {
    let schema = json!({"type":"object","properties":{"path":{"type":"string"},"limit":{"type":"integer","minimum":1,"maximum":10}},"required":["path"],"additionalProperties":false});
    let mut args = json!({"file_path":"a.rs","max_lines":"5"});
    normalize("read", &schema, &mut args);
    assert_eq!(args, json!({"path":"a.rs","limit":5}));
    assert!(crate::agent::run::calls::validate(&schema, &args).is_ok());
    let mut args = json!({"path":"a","file_path":"b","limit":"20"});
    normalize("read", &schema, &mut args);
    assert!(args.get("file_path").is_some());
    assert!(crate::agent::run::calls::validate(&schema, &args).is_err());
    let mut args = json!({"path":"a","limit":"20"});
    normalize("read", &schema, &mut args);
    assert!(crate::agent::run::calls::validate(&schema, &args).is_err());
}

#[test]
fn eval_shorthand_respects_language_offer_and_conflicts() {
    let schema = json!({"properties":{"language":{"enum":["js","py"]},"code":{"type":"string"}}});
    for (mut args, expected) in [
        (json!({"python":"x"}), json!({"language":"py","code":"x"})),
        (json!({"js":"x"}), json!({"language":"js","code":"x"})),
        (
            json!({"script":"x", "lang":"NodeJS"}),
            json!({"language":"js","code":"x"}),
        ),
        (
            json!({"js":"x", "python":"y"}),
            json!({"js":"x", "python":"y"}),
        ),
    ] {
        normalize("eval", &schema, &mut args);
        assert_eq!(args, expected);
    }
    let mut args = json!({"python":"x"});
    let schema = json!({"properties":{"language":{"enum":["js"]},"code":{"type":"string"}}});
    normalize("eval", &schema, &mut args);
    assert_eq!(args, json!({"python":"x"}));
}

#[test]
fn grep_old_parameter_names_map_onto_the_simpler_ones() {
    let parameters = &json!({"type":"object","properties":{"pattern":{"type":"string"},"literal":{"type":"boolean"},"limit":{"type":"integer","minimum":1,"maximum":1000}},"required":["pattern"],"additionalProperties":false});
    for old in ["max_results", "max_matches"] {
        let mut args = json!({"pattern":"fn","fixed_string":true});
        args[old] = json!(5);
        normalize("grep", parameters, &mut args);
        assert_eq!(
            args,
            json!({"pattern":"fn","literal":true,"limit":5}),
            "{old}"
        );
        assert!(crate::agent::run::calls::validate(parameters, &args).is_ok());
    }
    // An explicit current name wins; the stale duplicate is dropped, not merged.
    let mut both = json!({"pattern":"fn","limit":5,"max_results":7});
    normalize("grep", parameters, &mut both);
    assert_eq!(both, json!({"pattern":"fn","limit":5}));
}

#[test]
fn bash_async_alias_maps_onto_background() {
    let parameters = &json!({"type":"object","properties":{"command":{"type":"string"},"background":{"type":"boolean"}},"required":["command"],"additionalProperties":false});
    let mut args = json!({"command":"sleep 1","async":true});
    normalize("bash", parameters, &mut args);
    assert_eq!(args, json!({"command":"sleep 1","background":true}));
    let mut off = json!({"command":"ls","async":false});
    normalize("bash", parameters, &mut off);
    assert_eq!(off, json!({"command":"ls"}));
}

#[test]
fn compat_wraps_singletons_converts_read_end_line_and_coerces_case_insensitive_bools() {
    let read_schema = json!({
        "type": "object",
        "properties": {
            "path": {"type": "string"},
            "paths": {"type": "array", "items": {"type": "string"}},
            "offset": {"type": "integer", "minimum": 1},
            "limit": {"type": "integer", "minimum": 1}
        },
        "additionalProperties": false
    });
    let mut read_range = json!({"path": "a.rs", "start_line": 10, "end_line": 25});
    normalize("read", &read_schema, &mut read_range);
    assert_eq!(
        read_range,
        json!({"path": "a.rs", "offset": 10, "limit": 16})
    );

    let mut read_singleton = json!({"paths": "a.rs"});
    normalize("read", &read_schema, &mut read_singleton);
    assert_eq!(read_singleton, json!({"paths": ["a.rs"]}));

    let mut batch = json!({"path":["x,y.csv:profile", "src/lib.rs:1-5"]});
    normalize("read", &read_schema, &mut batch);
    assert_eq!(
        batch,
        json!({"paths":["x,y.csv:profile", "src/lib.rs:1-5"]})
    );
    for original in [
        json!({"path":["a"], "paths":["b"]}),
        json!({"path":["a", 2]}),
        json!({"path":"a,b"}),
    ] {
        let mut args = original.clone();
        normalize("read", &read_schema, &mut args);
        assert_eq!(args, original);
    }

    let grep_schema = json!({
        "type": "object",
        "properties": {
            "pattern": {"type": "string"},
            "path": {"type": "string"},
            "ignore_case": {"type": "boolean"},
            "literal": {"type": "boolean"}
        },
        "additionalProperties": false
    });
    let mut grep_args = json!({
        "pattern": "foo",
        "dir": "src",
        "case_insensitive": "True",
        "fixed_strings": "FALSE"
    });
    normalize("grep", &grep_schema, &mut grep_args);
    assert_eq!(
        grep_args,
        json!({"pattern": "foo", "path": "src", "ignore_case": true, "literal": false})
    );

    let catalog = vec!["read".into(), "edit".into(), "glob".into(), "bash".into()];
    assert_eq!(canonical_name("view_file", &catalog), "read");
    assert_eq!(canonical_name("str_replace", &catalog), "edit");
    assert_eq!(canonical_name("list_files", &catalog), "glob");
    assert_eq!(canonical_name("execute_command", &catalog), "bash");
}

#[test]
fn extension_scalars_are_recursive_and_a_plain_string_is_a_one_item_list() {
    let schema = json!({"type":"object","properties":{"tasks":{"type":"array","items":{"type":"object","properties":{"investigation":{"type":"boolean"}}}},"evidence":{"type":"array","items":{"type":"string"}}}});
    let mut args = json!({"tasks":[{"investigation":"true"}],"evidence":"a:1"});
    normalize("todo", &schema, &mut args);
    assert_eq!(args["tasks"][0]["investigation"], true);
    assert_eq!(args["evidence"], json!(["a:1"]));
}

#[test]
fn structural_repair_is_schema_directed_and_preserves_invalid_conflicts() {
    let schema = json!({"type":"object","properties":{
        "path":{"type":"string"}, "limit":{"type":"integer"},
        "tasks":{"type":"array","items":{"type":"object","properties":{
            "enabled":{"type":"boolean"}},"required":["enabled"],"additionalProperties":false}},
        "content":{"type":"string"}},"required":["path"],"additionalProperties":false});
    let mut args = json!({"\"path\"":"a", "limit":null,
        "tasks":"[{\"enabled\":\"true\"}]", "content":"{\"x\":null}"});
    normalize("read", &schema, &mut args);
    assert_eq!(
        args,
        json!({"path":"a","tasks":[{"enabled":true}],"content":"{\"x\":null}"})
    );
    assert!(crate::agent::run::calls::validate(&schema, &args).is_ok());
    for mut args in [
        json!({"path":"a","\"path\"":"b"}),
        json!({"path":null}),
        json!({"path":"a","unknown":"value"}),
        json!({"path":"a","tasks":"not JSON"}),
    ] {
        normalize("read", &schema, &mut args);
        assert!(
            crate::agent::run::calls::validate(&schema, &args).is_err(),
            "{args}"
        );
    }
    // Undeclared fields that carry no value ask for nothing and are dropped from closed records.
    let mut args = json!({"path":"a","unknown":null,"blank":"","none":[],"empty":{}});
    normalize("read", &schema, &mut args);
    assert_eq!(args, json!({"path":"a"}));
    let schema = json!({"type":"object","properties":{"nullable":{"type":["null","string"]}}});
    let mut args = json!({"nullable":null});
    normalize("extension", &schema, &mut args);
    assert!(args.get("nullable").is_some());
}

#[test]
fn common_client_spellings_map_only_onto_declared_properties() {
    let catalog = vec!["web_fetch".into(), "web_search".into(), "edit".into()];
    assert_eq!(canonical_name("WebFetch", &catalog), "web_fetch");
    assert_eq!(
        canonical_name("functions.WebSearch", &catalog),
        "web_search"
    );
    assert_eq!(canonical_name("WebFetch", &["read".into()]), "WebFetch");
    let schema = json!({"type":"object","properties":{"path":{"type":"string"},"old_string":{"type":"string"},"new_string":{"type":"string"},"replace_all":{"type":"boolean"}},"required":["path","old_string","new_string"],"additionalProperties":false});
    let mut args = json!({"filePath":"a","oldString":"x","newString":"y","replaceAll":"true"});
    normalize("edit", &schema, &mut args);
    assert_eq!(
        args,
        json!({"path":"a","old_string":"x","new_string":"y","replace_all":true})
    );
    assert!(crate::agent::run::calls::validate(&schema, &args).is_ok());
    let schema = json!({"type":"object","properties":{"command":{"type":"string"},"cwd":{"type":"string"}},"required":["command"],"additionalProperties":false});
    let mut args = json!({"command":"ls","workdir":"src"});
    normalize("bash", &schema, &mut args);
    assert_eq!(args, json!({"command":"ls","cwd":"src"}));
}

#[test]
fn a_list_without_brackets_is_decoded_and_only_possible_lists_stay_errors() {
    let schema = json!({"type":"object","properties":{"query":{"type":"string"},"keywords":{"type":"array","items":{"type":"string"}},"ids":{"type":"array","items":{"type":"integer"}}},"required":["query"],"additionalProperties":false});
    // The JSON text of `["calc", "add"]` without its brackets, as Claude sent it to `find`.
    let mut args = json!({"query":"q","keywords":"calc\", \"add"});
    normalize("find", &schema, &mut args);
    assert_eq!(args["keywords"], json!(["calc", "add"]));
    assert!(crate::agent::run::calls::validate(&schema, &args).is_ok());
    // Any tool: a plain string is a one-item list.
    for text in ["calc", "say \"hi\""] {
        let mut args = json!({"query":"q","keywords":text});
        normalize("extension", &schema, &mut args);
        assert_eq!(args["keywords"], json!([text]), "{text}");
        assert!(crate::agent::run::calls::validate(&schema, &args).is_ok());
    }
    // A comma or line break may be a list that lost its brackets: not guessed outside `find`.
    for text in ["DEFAULT_PAGE_SIZE, page_size", "a\\nb\", 1", "a\nb"] {
        let mut args = json!({"query":"q","keywords":text});
        normalize("extension", &schema, &mut args);
        assert_eq!(args["keywords"], json!(text), "{text}");
        assert!(crate::agent::run::calls::validate(&schema, &args).is_err());
    }
    // A list of non-strings is not decoded this way.
    let mut args = json!({"query":"q","ids":"1\", \"2"});
    normalize("find", &schema, &mut args);
    assert_eq!(args["ids"], json!("1\", \"2"));
}

#[test]
fn find_single_keyword_is_one_literal_not_a_split_list() {
    let schema = json!({"type":"object","properties":{
        "query":{"type":"string"},
        "keywords":{"type":"array","maxItems":32,"items":{"type":"string","minLength":1,"maxLength":256}},
        "paths":{"type":"array","items":{"type":"string"}}
    },"required":["query"],"additionalProperties":false});
    for keyword in [
        "_collect_factor_and_dimension",
        "DEFAULT_PAGE_SIZE, page_size",
        "say \"hi\"",
        "距離",
    ] {
        let mut args = json!({"query":"units", "keywords":keyword});
        normalize("find", &schema, &mut args);
        assert_eq!(args["keywords"], json!([keyword]));
        assert!(crate::agent::run::calls::validate(&schema, &args).is_ok());
    }
    for keyword in [String::new(), "a".repeat(257)] {
        let mut args = json!({"query":"units", "keywords":keyword});
        normalize("find", &schema, &mut args);
        assert!(crate::agent::run::calls::validate(&schema, &args).is_err());
    }
    let mut args = json!({"query":"units", "keywords":"SI"});
    normalize("extension", &schema, &mut args);
    assert_eq!(args["keywords"], json!(["SI"]));
    let mut args = json!({"query":"units", "paths":"SI"});
    normalize("find", &schema, &mut args);
    assert_eq!(args["paths"], json!(["SI"]));
    // Outside `find`'s keyword field, a string that may be a list is left for the validator.
    let mut args = json!({"query":"units", "paths":"a, b"});
    normalize("find", &schema, &mut args);
    assert_eq!(args["paths"], "a, b");
    let string_schema = json!({"type":"object","properties":{"keywords":{"type":"string"}}});
    let mut args = json!({"keywords":"SI"});
    normalize("find", &string_schema, &mut args);
    assert_eq!(args["keywords"], "SI");
}

#[test]
fn replace_arguments_never_translate_into_a_hashline_patch() {
    let schema = crate::tools::edit::editing::schema(crate::config::types::EditMode::Hashline);
    let parameters = &schema["function"]["parameters"];
    let original = json!({"path":"dungeon_game.py","old_string":"print(\"","new_string":"print()"});
    let mut arguments = original.clone();
    normalize("edit", parameters, &mut arguments);
    assert_eq!(
        arguments, original,
        "compatibility must not invent line anchors"
    );
    assert!(crate::agent::run::calls::validate(parameters, &arguments).is_err());
    let original = json!({"input":"[dungeon_game.py#ABCD]\nPUT 25.=26:\n+print()\n+print(f\"場所: {room}\\n\")"});
    let mut arguments = original.clone();
    normalize("edit", parameters, &mut arguments);
    assert_eq!(
        arguments, original,
        "patch strings are opaque to normalization"
    );
    assert!(crate::agent::run::calls::validate(parameters, &arguments).is_ok());
}

#[test]
fn identifier_variants_are_schema_directed_and_do_not_change_payloads() {
    let catalog = vec!["custom_lookup".into(), "read".into()];
    assert_eq!(canonical_name("customLookup", &catalog), "custom_lookup");
    assert_eq!(canonical_name("Read-File", &catalog), "read");
    assert_eq!(canonical_name("readFile", &["write".into()]), "readFile");
    assert_eq!(canonical_name("mcp_ab", &["mcp__ab".into()]), "mcp_ab");
    let schema = json!({"type":"object", "additionalProperties":false, "properties":{
        "action":{"type":"string","enum":["trace_start","snapshot","screenshot"]},
        "options":{"type":"array","items":{"type":"object","additionalProperties":false,"properties":{
            "max_count":{"type":"integer"}, "text":{"type":"string"}}}},
        "payload":{"type":"object","properties":{"keep_key":{"type":"string"}}}
    }});
    let mut args = json!({"operation":"TraceStart","options":[{"max-count":"2","text":" TraceStart "}],"payload":{"keepKey":"untouched"}});
    normalize("extension", &schema, &mut args);
    assert_eq!(
        args,
        json!({"action":"trace_start","options":[{"max_count":2,"text":" TraceStart "}],"payload":{"keepKey":"untouched"}})
    );
    assert!(crate::agent::run::calls::validate(&schema, &args).is_ok());
    let mut args = json!({"action":"capture"});
    normalize("browser", &schema, &mut args);
    assert_eq!(args, json!({"action":"screenshot"}));
}

#[test]
fn spelling_collisions_and_unknown_actions_are_not_guessed() {
    let names = vec!["get_info".into(), "getInfo".into()];
    assert_eq!(canonical_name("Get-Info", &names), "Get-Info");
    assert_eq!(canonical_name("tools.getInfo", &names), "getInfo");
    let schema = json!({"type":"object","additionalProperties":false,"properties":{
        "max_count":{"type":"integer"}, "wait_for":{}, "waitFor":{},
        "action":{"type":"string","enum":["log_in","logIn","shutdown"]}
    }});
    for original in [
        json!({"maxCount":1,"max-count":2}),
        json!({"maxCount":1,"max_count":2}),
        json!({"Wait-For":1}),
        json!({"action":"LOG-IN"}),
        json!({"action":"shutdow"}),
    ] {
        let mut args = original.clone();
        normalize("extension", &schema, &mut args);
        assert_eq!(args, original);
        assert!(crate::agent::run::calls::validate(&schema, &args).is_err());
    }
}

#[test]
fn nullable_scalar_repair_requires_one_unambiguous_non_string_type() {
    let schema = json!({"type":"object","additionalProperties":false,"properties":{
        "items":{"type":"array","items":{"type":["integer","null"],"minimum":1}},
        "flag":{"type":["null","boolean"]}, "ratio":{"type":["number","null"]},
        "nullable":{"type":["integer","null"]},"text":{"type":["integer","string"]},
        "ambiguous":{"type":["integer","number","null"]}
    }});
    let mut args =
        json!({"items":["2",null],"flag":"false","ratio":"1.5","nullable":null,"text":"2"});
    normalize("my_extension", &schema, &mut args);
    assert_eq!(
        args,
        json!({"items":[2,null],"flag":false,"ratio":1.5,"nullable":null,"text":"2"})
    );
    assert!(crate::agent::run::calls::validate(&schema, &args).is_ok());
    for (bad, expected) in [
        (json!({"flag":"yes"}), json!({"flag":"yes"})),
        (json!({"ambiguous":"4"}), json!({"ambiguous":"4"})),
        (json!({"items":["0"]}), json!({"items":[0]})),
    ] {
        let mut args = bad;
        normalize("my_extension", &schema, &mut args);
        assert_eq!(args, expected);
        assert!(crate::agent::run::calls::validate(&schema, &args).is_err());
    }
}

#[test]
fn quoted_keys_are_data_in_open_maps_and_must_not_break_ties_in_closed_records() {
    for closed in [true, false] {
        let schema = json!({"type":"object","additionalProperties":!closed,"properties":{"max_count":{"type":"integer"}}});
        let mut single = json!({"\"max_count\"":3});
        normalize("custom", &schema, &mut single);
        assert_eq!(
            single,
            if closed {
                json!({"max_count":3})
            } else {
                json!({"\"max_count\"":3})
            }
        );
        let mut optional_null = json!({"\"max_count\"":null});
        normalize("custom", &schema, &mut optional_null);
        assert_eq!(
            optional_null,
            if closed {
                json!({})
            } else {
                json!({"\"max_count\"":null})
            }
        );
        let both = json!({"maxCount":2,"\"max_count\"":3});
        let mut actual = both.clone();
        normalize("custom", &schema, &mut actual);
        assert_eq!(actual, both);
    }
}

#[test]
fn empty_string_aliases_are_renamed_before_empty_field_pruning() {
    let edit_schema = crate::tools::edit::editing::schema(crate::config::types::EditMode::Replace);
    let edit_params = &edit_schema["function"]["parameters"];
    let mut delete_edit = json!({"file_path":"a.rs","old":"remove_me","new":""});
    assert!(normalize("edit", edit_params, &mut delete_edit));
    assert_eq!(
        delete_edit,
        json!({"path":"a.rs","old_string":"remove_me","new_string":""})
    );
    assert!(crate::agent::run::calls::validate(edit_params, &delete_edit).is_ok());

    let write_schema = json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["path", "content"],
        "properties": {
            "path": {"type": "string"},
            "content": {"type": "string"}
        }
    });
    let mut empty_write = json!({"file_path":"empty.txt","text":""});
    assert!(normalize("write", &write_schema, &mut empty_write));
    assert_eq!(empty_write, json!({"path":"empty.txt","content":""}));
    assert!(crate::agent::run::calls::validate(&write_schema, &empty_write).is_ok());
}

#[test]
#[ignore = "local normalization timing experiment, not a CI latency threshold"]
fn ordinary_call_normalization_timing() {
    use std::{hint::black_box, time::Instant};
    let cases = [
        (
            "read",
            json!({"type":"object","properties":{"path":{"type":"string"}},"additionalProperties":false}),
            json!({"path":"src/main.rs"}),
        ),
        (
            "custom",
            json!({"type":"object","properties":{"rows":{"type":"array","items":{"type":"object","properties":{"count":{"type":"integer"},"text":{"type":"string"}},"additionalProperties":false}}},"additionalProperties":false}),
            json!({"rows":[{"count":2,"text":"007"},{"count":3,"text":"src"}]}),
        ),
    ];
    for (name, schema, original) in cases {
        let mut args = original.clone();
        let mut samples = Vec::new();
        for batch in 0..25 {
            let started = Instant::now();
            for _ in 0..2000 {
                normalize(name, black_box(&schema), black_box(&mut args));
            }
            let elapsed = started.elapsed().as_nanos() / 2000;
            assert_eq!(args, original);
            if batch >= 4 {
                samples.push(elapsed);
            }
        }
        samples.sort_unstable();
        eprintln!(
            "{name}: median {} ns/call, p95 batch {} ns/call",
            samples[10], samples[19]
        );
    }
}

#[test]
fn a_github_watch_keeps_its_name_as_a_label_not_a_job_source() {
    let schema = json!({"type":"object","properties":{}});
    let mut github =
        json!({"action":"watch","name":"ci","github_repo":"o/r","head_sha":"a".repeat(40)});
    normalize("bg", &schema, &mut github);
    assert_eq!(github["name"], "ci", "{github}");
    assert!(github.get("job").is_none(), "{github}");
    // A bare named watch still means the job of that name.
    let mut job = json!({"action":"watch","name":"bg3"});
    normalize("bg", &schema, &mut job);
    assert_eq!(job["job"], "bg3", "{job}");
}

#[test]
fn lossless_shapes_before_admission() {
    let schema = json!({"type":"object","properties":{
        "rows":{"type":"array","items":{"type":"object","additionalProperties":false,
          "properties":{"label":{"type":"string"}},"required":["label"]}},
        "limit":{"type":"integer","maximum":9},"payload":{"type":"string"}
    }});
    for public in [false, true] {
        let repair = if public { normalize_public } else { normalize };
        let mut accepted = 0;
        for mut input in [
            json!({"rows":{"label":"007"}}),
            json!({"limit":"3.00"}),
            json!({"payload":"3.00"}),
        ] {
            repair("custom", &schema, &mut input);
            accepted += usize::from(crate::runtime::arguments::validate(&schema, &input).is_ok());
            assert!(!repair("custom", &schema, &mut input));
        }
        eprintln!("public={public}: {accepted}/3 admitted");
        assert_eq!(accepted, 3);
        for bad in [
            json!({"limit":"3.01"}),
            json!({"limit":"10.0"}),
            json!({"limit":"1e3"}),
            json!({"rows":{"label":"x","other":true}}),
        ] {
            let mut input = bad;
            repair("custom", &schema, &mut input);
            assert!(crate::runtime::arguments::validate(&schema, &input).is_err());
        }
    }
}

#[test]
fn record_repair_never_guesses_open_maps_or_combines_variants() {
    for items in [
        json!({"type":"object"}),
        json!({"type":"object","additionalProperties":false,"properties":{"value":{"type":"string"}}}),
        json!({"type":"object","additionalProperties":false,"required":["value"],
            "properties":{"value":{"type":"string"}}, "anyOf":[{},{}]}),
    ] {
        let schema = json!({"properties":{"rows":{"type":"array","items":items}}});
        let mut args = json!({"rows":{"value":"data"}});
        assert!(!normalize("external", &schema, &mut args));
    }
    assert_eq!(
        integer_text("9007199254740993.00"),
        Some(json!(9007199254740993u64))
    );
    for invalid in [
        "1.",
        "0.5",
        "1.0000000000000000001",
        "18446744073709551616.0",
    ] {
        assert_eq!(integer_text(invalid), None);
    }
}
