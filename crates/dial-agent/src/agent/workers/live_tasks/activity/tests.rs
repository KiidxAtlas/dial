use super::*;
use crate::agent::workers::child_transcript::ChildTranscript;
use crate::config::paths::Layout;
use serde_json::json;

#[test]
fn preview_follows_public_entry_ordinals_and_replaces_provisional_prose() {
    let project = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let layout = Layout::with_user_dir(project.path(), home.path().to_owned()).unwrap();
    let transcript = ChildTranscript::create(
        &layout,
        "session",
        "task-1",
        json!({"resume_contract":"header-private"}),
    )
    .unwrap();
    let reader = transcript.reader();
    let mut follow = Follow::default();
    for msg in [
        json!({"role":"user","content":"Initial prompt"}),
        json!({"role":"system","content":"system-private"}),
        json!({"role":"assistant","content":[{"type":"thinking","text":"reasoning-private"},{"type":"text","text":"Public\nprose"}],"tool_calls":[{"function":{"name":"read","arguments":"arguments-private"}}]}),
        json!({"role":"tool","content":"output-private","is_error":true}),
    ] {
        transcript.record(&msg).unwrap();
    }
    let secret = format!("sk-ant-{}", "a1".repeat(20));
    transcript
        .assistant_stream(Some(&format!("Draft {secret}")))
        .unwrap();
    let first = serde_json::to_value(follow.advance(&reader).unwrap()).unwrap();
    assert_eq!(
        first[0],
        json!({"kind":"message","title":"prompt","entry":0,"summary":"Initial prompt"})
    );
    assert_eq!(
        first[1],
        json!({"kind":"response","title":"response","entry":1,"summary":"Public prose"})
    );
    assert_eq!(
        first[2],
        json!({"kind":"tool","title":"read","entry":1,"summary":""})
    );
    assert_eq!(
        first[3],
        json!({"kind":"error","title":"tool failed","entry":2,"summary":""})
    );
    assert_eq!(first[4]["entry"], serde_json::Value::Null);
    assert!(
        first[4]["summary"]
            .as_str()
            .unwrap()
            .starts_with("Draft [REDACTED:")
    );
    let json = first.to_string();
    assert!(!json.contains("-private") && !json.contains(&secret));
    assert_eq!(
        serde_json::to_value(follow.advance(&reader).unwrap()).unwrap(),
        first
    );

    for i in 0..30 {
        transcript
            .record(
                &json!({"role":"assistant","content":format!("settled {i} {}", "🧪".repeat(300))}),
            )
            .unwrap();
    }
    let recent = follow.advance(&reader).unwrap();
    assert_eq!(recent.len(), 24);
    assert_eq!(recent.first().unwrap().entry, Some(9));
    assert_eq!(recent.last().unwrap().entry, Some(32));
    assert!(
        recent
            .iter()
            .all(|row| row.summary.starts_with("settled ") && row.summary.chars().count() <= 160)
    );
}
