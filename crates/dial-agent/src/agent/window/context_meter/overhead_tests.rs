use super::*;
use crate::llm::wire::{json_bytes, wire_message_bytes};
use serde_json::json;

fn overhead_of(request: &Chat) -> RequestOverhead {
    let accounting = crate::agent::compact::compaction::request_accounting_with_policy(
        request,
        &crate::config::compaction::CompactionConfig::default(),
        crate::config::compaction::CompactionIdentity {
            provider: "test",
            model: "test",
            agent: None,
        },
    );
    overhead(request, &accounting)
}
#[test]
fn categories_are_disjoint_and_preserve_the_total_estimate() {
    let mut request = Chat {
        messages: vec![],
        tools: vec![],
        temperature: 0.0,
        max_tokens: 8192,
        seed: None,
    };
    request.messages = vec![
        json!({"role":"system","content":"rules \"quoted\"\n\\escaped 雪","dial_transient":true}),
        json!({"role":"developer","content":"developer café"}),
        json!({"role":"tool","content":"evidence\t\u{0001}"}),
        json!({"role":"user","content":"[Current task evidence packet; harness context]\n{}"}),
        json!({"role":"user","content":"task 日本語"}),
        json!({"role":"user","content":"transient 尾","dial_transient":true}),
    ];
    request.tools = vec![json!({"type":"function","description":"\"雪\"\n\\"})];
    let cost = overhead_of(&request);
    let estimates = cost.estimates;
    assert!(estimates.estimated_history_tokens > 0);
    assert!(estimates.estimated_request_tail_tokens > 0);
    assert!(estimates.estimated_system_tokens > 0);
    assert!(estimates.estimated_tool_schema_tokens > 0);
    assert_eq!(
        estimates.estimated_fixed_tokens,
        estimates.estimated_system_tokens
            + estimates.estimated_tool_schema_tokens
            + estimates.estimated_request_tail_tokens
    );
    let total: usize = request
        .messages
        .iter()
        .map(wire_message_bytes)
        .sum::<usize>()
        + request.tools.iter().map(json_bytes).sum::<usize>();
    assert_eq!(cost.total(), total);
    use crate::llm::prompt::Band;
    assert_eq!(
        cost.system_by_band[&Band::Volatile],
        wire_message_bytes(&request.messages[0])
    );
    assert_eq!(
        cost.system_by_band[&Band::Stable],
        wire_message_bytes(&request.messages[1])
    );
    assert_eq!(
        cost.system_by_band.values().sum::<usize>(),
        cost.system_bytes
    );
    assert_eq!(
        cost.economy_system_bytes
            + cost.history_bytes
            + cost.request_tail_bytes
            + cost.tool_schema_bytes,
        total
    );
    assert_eq!(
        cost.economy_system_bytes,
        request.messages[..2]
            .iter()
            .map(wire_message_bytes)
            .sum::<usize>()
    );
    assert_eq!(
        cost.request_tail_bytes,
        wire_message_bytes(&request.messages[5])
    );
    assert_eq!(
        cost.history_bytes,
        request.messages[2..5]
            .iter()
            .map(wire_message_bytes)
            .sum::<usize>()
    );
}

#[test]
fn internal_evidence_metadata_does_not_inflate_request_economy() {
    let mut request = Chat {
        messages: vec![json!({"role":"tool","content":"source evidence"})],
        tools: vec![],
        temperature: 0.0,
        max_tokens: 512,
        seed: None,
    };
    let before = overhead_of(&request);
    request.messages[0]["dial_evidence"] =
        json!({"artifact":"artifact://source", "internal":"x".repeat(40_000)});
    let after = overhead_of(&request);
    assert_eq!(before.total(), after.total());
    assert_eq!(before.history_bytes, after.history_bytes);
    assert_eq!(before.tool_result_bytes, after.tool_result_bytes);
}
