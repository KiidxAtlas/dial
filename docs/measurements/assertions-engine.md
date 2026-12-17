# Engine and integration assertion review

The [same-name scan](rust-assertion-audit.md#reproduce-the-candidate-list) against `archive/tests/original.zip` yielded 100 replacements overall at working-tree fingerprint `c0133197f0936ec002c672e3a2830dff735bc20919f31d709bfc57f9e2a1eb7c`, not the earlier 86. These 26 rows use **archived ownership** and current paths. Both moves are noted. This compares test inputs, checks and relevant helpers, not execution or coverage. “Changed” identifies different expectations, not approval to retire the old ones. “Shared digest” flags lost independence even though the helper currently implements lowercase SHA-256 (`crates/dial-core/src/lib.rs:51–66`).

## `crates/dial-agent/src/agent/`

| Current source | Archived test | Classification | Evidence |
| --- | --- | --- | --- |
| `base/lifecycle/tests.rs` | `capability_prose_names_only_tools_that_are_offered_or_loadable` | Extended | Empty and self-describing offers, offered web tools, load-first search and fetch-only cases remain with direct use off. With it on, loadable search must say to use it and omit loading advice. |
| `compact/compaction/tests.rs` | `impossible_retained_context_is_rejected_before_requesting_a_summary` | Extended | Both branches still require failure via `err().expect`; only “fixed carry cannot fit” may yield `FixedContextOverflow`. |
| `run/turn/transition/tests.rs` | `steering_starts_the_instruction_over_but_keeps_turn_bounds_and_project_facts` | Adapted | After `failed_at(100)`, steering must restore retry readiness at 100 tokens on budget 100 instead of clearing a failure bit. This exercises both blocking and the growth threshold. |
| `run/turn/transition/tests.rs` | `a_rewritten_context_keeps_the_task_state` | Adapted | Same seeded failure; after rewrite, retry remains blocked even at 101 on budget 100. Above budget bypasses the floor, so this checks blocking, not the stored threshold (`run/engine.rs:195–204`). |
| `verify/checks/tests.rs` | `an_eval_recompute_naming_the_output_clears_a_validation_launch_gap` | Retained | `evidence_config` and `standalone_output` retain completion evidence, launch gap, one mutation and checkpointed `out.csv`. The loop still credits stale, raised and successful cells 0, 0 and 1 in order. |
| `verify/checks/tests.rs` | `hermetic_automatic_check_honors_denial_without_starting_a_process` | Retained | Explicit bash/touch deny rule still validated; `assert_automatic_check_denied` runs the same five-second touch check and requires `PermissionDenied` and absent workspace sentinel. |
| `verify/checks/tests.rs` | `plan_mode_refuses_automatic_check_even_with_auto_approval` | Retained | Plan mode on the hermetic agent still calls the same denial helper with `plan-only`; both classification and absence of `must-not-exist` are checked. |
| `window/context_notes/tests.rs` | `plan_digest_keeps_its_serialized_identity` | Shared digest | Same legacy bytes, but both expected and actual (`context_notes.rs:342`) use `dial_core::sha256_hex`. Serialization differences remain visible; a shared digest change could pass. |
| `workers/mailbox/tests.rs` | `a_project_peer_id_is_explained_and_not_delivered_by_the_team` | Changed | Peer ID error and failed broadcast remain. The error must now describe queuing for parent relay, not top-level-only delivery. Text alone does not verify relay. |
| `workers/side_questions/tests.rs` | `undelivered_results_are_not_evicted_and_delivered_results_are_bounded` | Retained | All retained jobs finish failed and undelivered, so the first filtered result selects the old front job. Overflow still fails; after delivery and replacement the count must equal the cap and that ID must be absent. |
| `workers/subagents/tests.rs` | `batches_are_validated_whole_and_capped` | Changed | Omitted `solution_space` now succeeds as `moderate`, explicit `s` survives and a boolean triggers an indexed type error. The old missing-field refusal is reversed. |
| `workflow/todo/tests.rs` | `todo_history_without_record_finding_still_projects` | Extended | Still projects a view history without `record_finding`; both historical schemas now strip the newer `depends_on` field and one retains `record_finding`. Both require successful projection with no replacement. |

## `crates/dial-tools/src/tools/` unless noted

| Current source | Archived test | Classification | Evidence |
| --- | --- | --- | --- |
| `edit/hashline/tests.rs` | `missing_snapshots_retain_every_files_required_ranges` | Extended | Missing reads must still report no read and retain retry ranges. Error text must also name both `a.txt:1-1` and `b.txt:1-1`. |
| `edit/hashline/tests.rs` | `stale_unread_anchors_do_not_witness_current_lines` | Extended | Same stale edit must fail without retry, now naming the fresh tag for the changed content and the `a.txt:1-3` read range. |
| `crates/dial-hashline/src/tests.rs` | `empty_put_bodies_and_sections_name_the_corrected_operation` | Changed | Moved from `edit/hashline`. Empty range and block replacements now become cuts; an empty section before a valid one is ignored. Lone empty insertion must report empty patch without CUT advice, not suggest removal. Mixed insertions check one surviving Put, not its anchor or body. |
| `edit/hashline/tests.rs` | `check_version_ranges_without_a_matching_witness_asks_for_a_targeted_read` | Changed | Same missing-witness refusal now requires a concrete `/w/a.txt:1-1` targeted read rather than the `START-END` placeholder. |
| `exec/eval/tests.rs` | `cancel_reports_and_preserves_idle_namespace_but_discards_active_namespace` | Changed | Code calls explicitly select JS; idle binding and PID retention, active cancellation and fresh undefined binding remain. No implicit JS execution is tested; code now requires a language (`exec/eval.rs:726–730`). |
| `fs/system/tests.rs` | `live_views_show_this_process_and_its_listening_socket` | Changed | Process limit 5 must now succeed with the header and at most five lines (exactly the smaller of five and the full count). Negative limit must fail. The original positive-limit refusal is reversed. |
| `knowledge/codebase/architecture/tests.rs` | `behavior_check_provenance_does_not_load_dependency_outlines` | Shared digest | Still compares against serialized `full.files`, but expected and recorded source fingerprints now share `dial_core::sha256_hex` (`architecture.rs:222`), masking a common digest regression. |
| `vcs/git_patch/tests.rs` | `selected_lines_pass_git_apply_check` | Extended | Temporary repo still uses `git apply --cached --check`. All 15 nonempty masks of four changes include the prior singles and full set, for both stage and reverse unstage. |

## `tests/integration/`

| Current source | Archived test | Classification | Evidence |
| --- | --- | --- | --- |
| `agent.rs` | `denied_and_readonly_mutations_never_touch_files` | Extended | Same denied ask case requires exactly one write approval; readonly without denial still has none. Adds readonly with denial and no approvals, preserving file and follow-up checks. |
| `agent/tool_catalog.rs` | `a_known_legacy_alias_loads_only_for_the_next_request_and_still_needs_approval` | Input gap | Moved from `agent.rs`. A read-only initial tool list and explicit canonical load alongside `search_web`, then alias retry, still check same-batch refusal, next offer, one approval and network denial. No longer isolates implicit loading by the alias alone followed by canonical retry. |
| `cli_print.rs` | `rpc_reports_worker_status_during_a_turn_without_tree_events` | Retained | Both polled and live outputs still equal the same singleton worker `notes@1` reference. Only the JSON array construction moved; live draft non-disclosure remains. |
| `cli_print/rpc_lifecycle.rs` | `acp_parked_sessions_restore_their_own_plan_mode_and_history` | Retained | `acp_plan_session` still initializes A, sends “prompt for A”, checks `end_turn` and sets plan mode before exercising independent session history. |
| `cli_print/rpc_lifecycle.rs` | `acp_forks_parked_history_and_reopens_closed_sessions_with_fresh_mode` | Retained | Same helper uses “original prompt” and checks `end_turn` before setting plan mode. Fork, close and reopen checks remain in the caller. |
| `cli_print/rpc_lifecycle.rs` | `live_listen_passes_images_to_the_provider` | Changed | Script permissions, command capture and PCM segments match. “Answer briefly.” must now occur in provider messages but not user content, prompt or saved messages, reversing the old content assertion. Saved transcript must contain the spoken request twice. |
