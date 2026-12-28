use super::*;
use crate::llm::local_format::gguf_fixtures::{header, string};

/// Written for these tests in the shapes real templates use.
const CHANNEL: &str = r#"{%- macro strip(text) -%}{{ text | trim }}{%- endmacro -%}
{{ bos_token }}{%- for message in messages -%}
{%- set role = 'model' if message.role == 'assistant' else message.role -%}
<|turn>{{ role }}
{% if message.get('reasoning') and message.get('tool_calls') -%}
<|channel>thought
{{ strip(message['reasoning']) }}
<channel|>
{%- endif -%}
{%- for call in message.tool_calls or [] -%}<|tool_call>{{ call.function.name }}{{ call.function.arguments | tojson(ensure_ascii=False) }}<tool_call|>{%- endfor -%}
{{ message.content }}<turn|>
{% endfor %}"#;

fn wrapped(before: &str, after: &str) -> String {
    format!(
        "{{% for m in messages %}}<|im_start|>{{{{ m.role }}}}\n{{% if m.reasoning_content %}}{before}{{{{ m.reasoning_content }}}}{after}{{% endif %}}{{{{ m.content }}}}<|im_end|>\n{{% endfor %}}"
    )
}

fn framing(open: &str, close: &str, label: Option<&str>) -> Option<ReasoningFraming> {
    Some(ReasoningFraming {
        open: open.into(),
        close: close.into(),
        label: label.map(str::to_owned),
    })
}

#[test]
fn markers_come_from_the_rendered_template() {
    let channel = framing("<|channel>thought", "<channel|>", Some("thought\n"));
    assert_eq!(derive(CHANNEL), channel, "kept only next to a tool call");
    for (before, after, expected) in [
        ("[THINK]", "[/THINK]", framing("[THINK]", "[/THINK]", None)),
        ("◁think▷", "◁/think▷", framing("◁think▷", "◁/think▷", None)),
        (
            "<seed:think>\n",
            "\n</seed:think>",
            framing("<seed:think>", "</seed:think>", None),
        ),
        // Not a whole line, so the answer could continue it: never offered as a label.
        ("<|r>plan: ", "<r|>", framing("<|r>", "<r|>", None)),
        ("<|r>one\ntwo\n", "<r|>", framing("<|r>", "<r|>", None)),
        // Built in, not special tokens, or also written around answers.
        ("<think>\n", "\n</think>\n\n", None),
        ("<thinking>", "</thinking>", None),
        ("Reasoning:\n", "\nAnswer:\n", None),
        ("<|r>", "<|im_end|>", None),
        ("<|im_start|>", "<r|>", None),
    ] {
        assert_eq!(
            derive(&wrapped(before, after)),
            expected,
            "{before:?} {after:?}"
        );
    }
}

#[test]
fn transformers_training_tags_do_not_stop_a_template() {
    let template = wrapped("{% generation %}<|r>note\n", "<r|>{%- endgeneration -%}");
    assert_eq!(
        derive(&template),
        framing("<|r>note", "<r|>", Some("note\n"))
    );
}

#[test]
fn unusable_templates_have_no_markers() {
    let endless = format!(
        "{}{}",
        "{% for a in range(9999) %}{% for b in range(9999) %}{% endfor %}{% endfor %}",
        wrapped("<|r>", "<r|>")
    );
    for template in [
        "",
        "{{ messages }",
        "{{ raise_exception('no') }}",
        "{% include 'other' %}",
        "{{ messages[0].content }}",
        &endless,
        &"x".repeat(MAX_TEMPLATE_BYTES + 1),
    ] {
        assert_eq!(derive(template), None, "{:?}", template.get(..40));
    }
}

#[test]
fn a_changed_template_file_replaces_the_remembered_markers() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(for_model(dir.path()), None);
    let file = dir.path().join("chat_template.jinja");
    fs::write(&file, CHANNEL).unwrap();
    let first = for_model(dir.path()).unwrap();
    assert_eq!(first.label.as_deref(), Some("thought\n"));
    assert!(Arc::ptr_eq(&first, &for_model(dir.path()).unwrap()));
    fs::write(&file, wrapped("[THINK]", "[/THINK]")).unwrap();
    assert_eq!(for_model(dir.path()).unwrap().open, "[THINK]");
    // Equal-length rewrites can share a timestamp on coarse filesystems.
    let modified = fs::metadata(&file).unwrap().modified().unwrap();
    fs::write(&file, wrapped("<think>", "</think>")).unwrap();
    fs::File::options()
        .write(true)
        .open(&file)
        .unwrap()
        .set_modified(modified)
        .unwrap();
    assert_eq!(for_model(dir.path()), None);
}

#[test]
fn a_gguf_file_or_folder_uses_its_embedded_template() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("model-Q4_K_M.gguf");
    let bytes = header(&[
        ("general.architecture", string("llama")),
        ("tokenizer.chat_template", string(CHANNEL)),
    ]);
    fs::write(&file, bytes).unwrap();
    for path in [file.as_path(), dir.path()] {
        assert_eq!(for_model(path).unwrap().open, "<|channel>thought");
    }
}

#[test]
fn installed_variants_must_agree() {
    let dir = tempfile::tempdir().unwrap();
    let variant = |name: &str, template: &str| {
        let path = dir.path().join(name);
        fs::create_dir(&path).unwrap();
        fs::write(path.join("chat_template.jinja"), template).unwrap();
        path
    };
    let four = variant("4bit", CHANNEL);
    let five = variant("5bit", CHANNEL);
    let other = variant("other", &wrapped("[THINK]", "[/THINK]"));
    assert!(agreed(&[four.clone(), five]).is_some());
    assert!(agreed(&[four.clone(), other]).is_none());
    assert!(agreed(&[four, dir.path().join("missing")]).is_none());
    assert!(agreed(&[]).is_none());
}

/// Optional: derives markers from every model LM Studio has downloaded on this machine.
#[test]
#[ignore = "reads the models installed in LM Studio"]
fn installed_lm_studio_templates_render() {
    let models = crate::config::paths::home_dir()
        .unwrap()
        .join(".lmstudio/models/lmstudio-community");
    let mut seen = 0;
    for entry in fs::read_dir(models).unwrap().flatten() {
        let Some(template) = catalog::chat_template(&entry.path()) else {
            continue;
        };
        let env = without_generation_tags(&template);
        let env = environment(&env).expect("template parses");
        assert!(render(&env, true, true).is_some(), "{:?}", entry.path());
        println!("{:?}: {:?}", entry.file_name(), derive(&template));
        seen += 1;
    }
    assert!(seen > 0);
}
