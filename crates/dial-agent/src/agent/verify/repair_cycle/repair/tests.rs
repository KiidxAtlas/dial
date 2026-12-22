use super::*;
use crate::llm::messages::WireForm;
use crate::llm::tool_dialect::ToolDialect;

/// A tool-recovery sample stores the failed request's messages next to the native tool schemas, so
/// it exists only for a form whose messages are the whole request. A tool dialect also rewrites
/// the body; its failures yield no sample. The table walks every dialect.
#[test]
fn recovery_samples_exist_only_for_forms_the_kept_messages_reproduce() {
    let context = vec![
        json!({"role":"system","content":"frozen"}),
        json!({"role":"system","content":"stable"}),
        json!({"role":"user","content":"read a","dial_evidence":"e1"}),
    ];
    let tools = [json!({"type":"function","function":{"name":"read"}})];
    let corrected = json!({"role":"assistant","content":null,"tool_calls":[{
        "id":"c2","type":"function","function":{"name":"read","arguments":"{\"path\":\"a\"}"}
    }]});
    let sample = |form| {
        let mut failed = Pending::new(context.clone(), form);
        failed.kinds.push("text_call".into());
        failed.reject(json!({"role":"assistant","content":"read(a)"}));
        failed.recovery_sample(&tools, corrected.clone(), "/workspace")
    };

    let canonical = sample(WireForm::Canonical).expect("canonical requests are captured");
    assert_eq!(
        canonical,
        json!({
            "context": [
                {"role":"system","content":"frozen"},
                {"role":"system","content":"stable"},
                {"role":"user","content":"read a"},
            ],
            "tools": tools, "corrected": corrected,
            "failure_kinds": ["text_call"],
            "rejected": [{"role":"assistant","content":"read(a)"}],
            "project_root": "/workspace",
        })
    );
    let local = sample(WireForm::SingleSystemPrefix).expect("single-prefix requests are captured");
    assert_eq!(
        local["context"],
        json!([
            {"role":"system","content":"frozen\n\nstable"},
            {"role":"user","content":"read a"},
        ])
    );

    let projected = ToolDialect::ALL
        .iter()
        .map(|dialect| WireForm::Dialect(*dialect))
        .chain([WireForm::UncapturedDialect]);
    for form in projected {
        assert_eq!(sample(form), None, "{form:?}");
    }
}
