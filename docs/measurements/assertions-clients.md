# Rust assertion review: Desktop, RPC, computer, storage and LLM

26 `replaced` cases from the [audit scan](rust-assertion-audit.md) against `archive/tests/original.zip`. Active test-span fingerprint `c0133197f0936ec002c672e3a2830dff735bc20919f31d709bfc57f9e2a1eb7c` (100 candidates overall, not the earlier 86). Paths are active; only the two provider tests moved. This compares source and fixtures, not test discovery, native execution or fault detection. “Retained” refers to the listed expectations, not unchanged production behavior.

## Desktop, RPC and storage

| Original test | Assessment | Evidence |
| --- | --- | --- |
| `unlocked_operations_attribute_changes_and_protect_other_chats` | Changed requirement | `apps/desktop/src-tauri/src/identities/agent/tests.rs`: both “another chat” refusals are gone. Updating the selected reviewer preserves its selection; deleting a selected copy clears the other chat's selection, attributes the change to the agent and leaves the reviewer intact. Consistent with [Unreleased](../../CHANGELOG.md), not parity. |
| `switching_chats_keeps_the_companion_playback_lane_until_it_drains` | Retained | `apps/desktop/src-tauri/src/tabs/tests.rs`: `get_mut(0).unwrap()` still targets index zero via `tabs.rs:1548`. Checks reading, then speaking false, then queue decrement before idle closure. |
| `busy_tab_keeps_latest_model_and_effort_until_both_settle` | Retained | Same tabs file and accessor. Send 1 releases model; stale model reply 42 does not advance, reply 2 releases high effort, thinking reply 3 settles it. Receipts still checked. |
| `steering_admission_keeps_owner_gate_and_never_trusts_client_verdict` | Extended | `crates/dial-app/src/rpc/research/tests.rs`: same confirmed promotion and pending bytes claiming success. Now `request` must pass decoding, confirmation and path validation (`research.rs:198`) before action fails. Pending unchanged, no active vector. |
| `capped_spool_keeps_head_marker_and_tail_and_hashes_stored_bytes` | Less independent oracle | `crates/dial-storage/src/storage/artifact/tests.rs`: still checks 16/48-byte ends, marker, 936 elided, scratch cleanup and URI from stored bytes. One-shot digest still checks streaming hash, but expected hex now shares `dial_core::hex` with `artifact.rs:605` instead of independent lower-hex formatting. |

## macOS input

`crates/dial-computer/src/computer/desktop/macos/input/tests.rs`. Typed Quartz accessors replace the old event methods and raw getters. The comparisons below concern event sequences and fields, not runtime equivalence of the bindings.

| Original test | Assessment | Evidence |
| --- | --- | --- |
| `computer_partial_held_key_delivery_still_releases_every_attempted_key` | Retained | Space down (49) still injects failure and forbids running hold. `shift_transition` and the expected array still require Shift 56 on, Space down/up with Shift, then Shift off. |
| `computer_cancelling_text_releases_current_grapheme_and_stops` | Retained | Same combining accent followed by “later”; cancel on down, error, exactly down/up, original token cancelled and fresh token valid. |
| `computer_event_source_never_suppresses_local_input` | Retained | Interval still zero. Loop checks permit-all filter for both suppression interval and remote mouse drag (`input.rs:367–371`); expected constants remain shared with setup. |
| `computer_interrupted_chord_releases_every_attempted_key` | Retained | Direct event types replace integer casts. Ctrl 59 on, Enter 36 down/up with Control, Ctrl off still required in order. |
| `computer_failed_modifier_press_leaves_no_flag_on_cleanup_releases` | Retained | Same failed Shift 56 press after Ctrl 59. Flags still progress Control only, both, Control only, neither on four modifier events. |

## LLM

Paths relative to `crates/dial-llm/src/llm/`. First row: `anthropic_oauth/tests.rs`. Next 13: `catalog/tests.rs`. Last two moved from `provider/tests.rs`.

| Original test | Assessment | Evidence |
| --- | --- | --- |
| `authorization_url_uses_pkce_scopes_and_state` | Changed input, stronger oracle | Short `verifier-123` no longer exercised. RFC 7636 Appendix B verifier and fixed expected challenge replace calling the challenge helper for the answer. State, method and scope checks remain. |
| `ollama_endpoint_accepts_bare_environment_host_and_preserves_explicit_scheme` | Retained | Same localhost and bracketed IPv6 hosts gain HTTP; HTTPS URL including `/v1` unchanged. |
| `contradictory_cache_write_buckets_leave_cost_unknown` | Retained | Both pricing paths still reject 6+5 of 10 and MAX+1 of MAX, accept partial 6+3 of 10. Fresh replies keep one completion token. |
| `model_kind_policy_is_shared_and_serialized_snake_case` | Mixed | All six kinds now check labels, JSON values, chat and entry policy including embedding; default and legacy Unknown remain. `to_value` checks `rerank` semantically, not the former exact quoted `to_string` bytes. |
| `declared_kinds_match_only_exact_documented_tokens` | Extended | Same seven positive tokens and four unknowns including empty string; now each tested directly and via type, task, pipeline_tag and non-declaring id. |
| `ollama_models_take_their_purpose_from_api_show_capabilities` | Extended | `ollama_listing` (line 750) probes tags and optional show, asserts reachable and exactly one result every time. Embedding availability, Qwen dual operations/insert/32768, Qwen and Gemma capability triples and missing-show unknowns remain. |
| `ollama_legacy_show_uses_architecture_pooling_but_does_not_override_capabilities` | Extended | Same helper adds status/count checks. BERT pooling yields embedding without capabilities, chat with completion, unknown with empty capabilities. |
| `hosted_catalog_capabilities_match_what_requests_assume` | Retained | Only top-level Gemini thinking changed to a loop; false and true both require the corresponding explicit reasoning value. |
| `old_gemini_cache_recovers_documented_image_output_without_rewriting_it` | Retained | `save_legacy_catalog` (line 1629) still writes keyed JSON privately and returns original bytes for comparison. Same model/URL lookup checks direct recovery, explicit disable, non-image and proxy exceptions. |
| `llama_cpp_and_ollama_report_the_context_they_actually_serve` | Retained | Same seven server/model outcomes: llama.cpp and loaded Qwen 4096, implicit latest 8192, missing model unknown, cold 40960, no API unknown, show-only 262144. |
| `image_generation_metadata_is_independent_of_image_input` | Extended | Input only, nested image output, text only, tool override and Router now checked through both API detection and metadata, with unchanged expected results. |
| `direct_image_providers_are_annotated_by_exact_documented_ids` | Extended | Five OpenAI and two xAI IDs retain API outcomes including near-miss; adds length, ordered IDs and image/non-chat checks for every positive. Gemini checks remain. |
| `supports_images_lets_explicit_disabled_veto_image_kind` | Extended | Same four rows yield false/true/true/false. Adds exact length and absent API for fourth; first image kind and fourth chat checks remain. |
| `model_card_front_matter_declares_a_purpose_exactly` | Retained | Same feature extraction and quoted generation tags; body only, after delimiter and unfamiliar tag remain unknown. |
| `steering_bypass_announces_changes_and_retains_status` | Extended | `provider/tests/local_runtime.rs`: first notice, repeat suppression, changed reason and post-use reset retained. Adds suppression after reset notice and checks stored reason every step. |
| `image_references_reach_both_provider_wire_formats` | Less independent oracle | `provider/tests/images.rs`: same PNG and both vision settings on both formats, wire fields and captured body comparison retained. Expected digest now calls the same `dial_core::sha256_hex` as `wire.rs:121`, no longer independently hashes and formats. |

For both digest rows, `crates/dial-core/src/lib.rs:52–66` implements lowercase hex and SHA-256. `crates/dial-core/src/runtime/evidence/tests.rs` separately pins the digest of `abc` in `digest_identifies_representation_bytes`. That checks a known vector, not these exact payloads; a shared implementation defect could escape the individual client checks.
