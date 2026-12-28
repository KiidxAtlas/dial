use super::*;

fn tool(name: &str, parameters: Value) -> Value {
    json!({"type":"function","function":{"name":name,"parameters":parameters}})
}

#[test]
fn only_tool_schema_refusals_are_recognized() {
    for text in [
        "Schema validation failed: [standard_violation] /oneOf/8/properties/all: property schema 'false' is not supported",
        "Invalid schema for function 'read': 'pattern' is not permitted",
        "tools.3.custom.input_schema: JSON schema is invalid. It must match JSON Schema draft 2020-12",
        "Unknown name \"const\" at 'tools[0].function_declarations[3].parameters'",
    ] {
        assert!(rejection(400, text).is_some(), "{text}");
        assert!(rejection(500, text).is_none(), "{text}");
    }
    for text in [
        "Invalid schema for response_format 'answer': property schema is wrong",
        "tool call validation failed: parameters for tool read did not match the tool schema",
        "prompt is too long: 210000 tokens > 200000 maximum",
        "tools: Tool names must be unique",
    ] {
        assert!(rejection(400, text).is_none(), "{text}");
    }
}

#[test]
fn keywords_are_read_from_the_refusal_but_not_from_property_names() {
    let names = |text: &str| named_keywords(text).into_iter().collect::<Vec<_>>();
    assert_eq!(names("'pattern' is not permitted"), ["pattern"]);
    assert_eq!(names("Unknown name \"const\" at 'tools[0]'"), ["const"]);
    assert_eq!(names("unsupported keyword: minLength"), ["minLength"]);
    assert_eq!(names("/properties/path/format: not supported"), ["format"]);
    assert!(names("/properties/pattern: property schema is not supported").is_empty());
    assert!(names("this format is not supported").is_empty());
    assert!(names(r#"{"title":"Bad Request"}"#).is_empty());
}

#[test]
fn dropping_a_keyword_keeps_same_named_properties_and_never_forbids_more() {
    let mut schema = json!({
        "type":"object",
        "properties":{
            "pattern":{"type":"string","pattern":"^a"},
            "kind":{"const":"x"}
        },
        "not":{"properties":{"kind":{"const":"y"}}},
        "oneOf":[{"required":["pattern"],"not":{"required":["kind"]}}]
    });
    drop_keywords(
        &mut schema,
        &BTreeSet::from(["pattern".to_owned(), "const".to_owned()]),
    );
    assert_eq!(
        schema,
        json!({
            "type":"object",
            "properties":{"pattern":{"type":"string"},"kind":{"enum":["x"]}},
            "oneOf":[{"required":["pattern"],"not":{"required":["kind"]}}]
        })
    );
}

#[test]
fn basic_schemas_keep_structure_and_resolve_references_and_unions() {
    let authored = json!({
        "type":"object",
        "additionalProperties":false,
        "$defs":{
            "item":{"type":"object","properties":{"id":{"type":"integer","minimum":1}},"required":["id"]},
            "tree":{"type":"object","properties":{"child":{"$ref":"#/$defs/tree"}}}
        },
        "properties":{
            "items":{"type":"array","items":{"$ref":"#/$defs/item"},"maxItems":3},
            "tree":{"$ref":"#/$defs/tree"},
            "note":{"anyOf":[{"type":"string","maxLength":9},{"type":"null"}],"description":"A note"},
            "level":{"enum":[1,2],"description":"Depth."},
            "either":{"type":["string","integer"]}
        },
        "required":["items"],
        "oneOf":[
            {"properties":{"action":{"const":"a"},"x":{"type":"string"},"note":false},"required":["action","x"]},
            {"properties":{"action":{"const":"b"},"x":false},"required":["action"]}
        ]
    });
    assert_eq!(
        basic(&authored),
        json!({
            "type":"object",
            "properties":{
                "items":{"type":"array","items":{"type":"object","properties":{"id":{"type":"integer"}},"required":["id"]}},
                "tree":{"type":"object","properties":{"child":{}}},
                "note":{"type":"string","description":"A note"},
                "level":{"type":"integer","description":"Depth. One of: 1, 2."},
                "either":{},
                "action":{"type":"string","enum":["a","b"]},
                "x":{"type":"string"}
            },
            "required":["action","items"]
        })
    );
}

#[test]
fn reference_expansion_is_bounded() {
    let mut definitions = Map::new();
    for level in 0..40 {
        let next = json!({"$ref": format!("#/$defs/d{}", level + 1)});
        definitions.insert(
            format!("d{level}"),
            json!({"type":"object","properties":{"a":next,"b":next}}),
        );
    }
    let flat = basic(&json!({"$defs":definitions,"properties":{"root":{"$ref":"#/$defs/d0"}}}));
    assert!(flat.to_string().len() < 1024 * 1024);
}

#[test]
fn a_refused_tool_is_found_by_name_or_by_its_index_in_the_sent_body() {
    let tools = [tool("read", json!({})), tool("bad", json!({}))];
    let flat = json!([{"name":"bad"},{"name":"read"}]);
    let gemini = json!([{"functionDeclarations":[{"name":"read"},{"name":"bad"}]}]);
    for (text, sent, expected) in [
        ("Invalid schema for function 'bad'", None, Some("bad")),
        (
            "tools.0.custom.input_schema: invalid",
            Some(&flat),
            Some("bad"),
        ),
        (
            "at 'tools[0].function_declarations[1].parameters'",
            Some(&gemini),
            Some("bad"),
        ),
        ("tools.7.input_schema: invalid", Some(&flat), None),
        ("tools.0.input_schema: invalid", None, None),
        ("/oneOf/8/properties/x: property schema", Some(&flat), None),
    ] {
        assert_eq!(
            refused_tool(text, &tools, sent).as_deref(),
            expected,
            "{text}"
        );
    }
}

#[test]
fn an_omission_ends_when_the_tools_schema_changes() {
    let old = tool("bad", json!({"type":"object"}));
    let fit = Fit {
        omitted: BTreeMap::from([("bad".to_owned(), digest(&old))]),
        ..Fit::default()
    };
    assert!(fit.tools(&[old]).is_empty());
    let new = tool("bad", json!({"type":"object","properties":{}}));
    assert_eq!(fit.tools(std::slice::from_ref(&new)), [new]);
}

#[test]
fn saved_fits_expire_and_a_damaged_file_is_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let path = cache_path(dir.path());
    write_private(&path, b"not json").unwrap();
    let entry = |checked_at| Entry {
        model: "m".into(),
        fit: Fit {
            basic: true,
            ..Fit::default()
        },
        checked_at,
    };
    save(dir.path(), "old", entry(unix_secs() - MAX_AGE_SECS)).unwrap();
    assert_eq!(lookup(Some(dir.path()), "old"), None);
    save(dir.path(), "new", entry(unix_secs())).unwrap();
    assert!(lookup(Some(dir.path()), "new").unwrap().basic);
    assert!(!read(&path).entries.contains_key("old"));
}
