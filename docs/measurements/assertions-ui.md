# Dial UI: same-name replacements

Static review of the [audit scan](rust-assertion-audit.md#reproduce-the-candidate-list) against `archive/tests/original.zip`. The working-tree scan now has 100 replacements across crates (formerly 86); all 48 UI candidates match at their original paths. Lines below refer to active test declarations. No lost UI behavior assertion identified in these rows; the old OpenRouter debug label is no longer required. This does not establish runtime equivalence, discovery or coverage.

**Helper** moves the predicate into shared code; **Table** retains expected outcomes across cases; **Extended** adds checks; **Adapted** updates event contracts. Input or observation differences are noted separately.

## `crates/dial-ui/src/ui/composer/tests.rs`

`assert_rows_fit` (475) checks `text::line_width` on every row against the supplied width. `screen` (485) still calls `lines` on the same view. Setup helpers (541–568) reuse the constructors and busy flag; `open_choice` sets the draft then presses Enter. `assert_immediate_routes` (4407) expects the exact singleton on the selected lane and empty vectors elsewhere. Auto reads the queue, explicit routes read separate typed items (`composer/queue.rs`).

| Archived test | Active line | Classification | Evidence |
| --- | ---: | --- | --- |
| `footer_drops_whole_items_at_exact_width_boundaries` | 999 | Helper | Box and line, widths 0–120: every busy row still fits; whole-item boundary checks remain. |
| `unmatched_completion_rows_are_informational_and_width_safe` | 1042 | Helper | Unmatched completion rows still checked at 0–80 alongside cursor bounds and dim message styling. |
| `key_release_events_are_ignored` | 1283 | Table | Release of x on empty and Enter on text must each yield None and preserve draft. Empty draft now explicitly set rather than implicit at construction. |
| `newline_keys_insert_and_enter_submits_without_trimming_or_sending_blanks` | 1299 | Extended | Still types Shift+Enter, Alt+Enter and Ctrl+J in sequence, checks exact submitted lines, cleared draft, blanks and history. Also checks Shift+Enter returns None and runs without enhancement or Alt+Enter. |
| `ctrl_p_browses_history_up_like_ctrl_n_browses_down_when_no_menu_is_open` | 1616 | Extended | Ctrl+P, P, N still traverse recent, older, recent; now requires None at every step, not just the first. |
| `the_newline_hint_names_a_chord_the_terminal_can_send` | 1670 | Table | Enhanced true then false still requires exact Shift+Enter then Ctrl+J newline hints. |
| `ctrl_d_exits_only_on_an_empty_idle_draft_and_esc_is_inert_when_idle` | 1700 | Helper | Exit arming still requires “again to exit” on the last row at 80 before second Ctrl+D exits. |
| `right_accepts_the_ghost_enter_sends_only_typed_text_and_esc_hides_it_until_editing` | 2300 | Helper | Same row 1 at 60 hides “recent prompt” on Esc and restores it after editing; acceptance and submission assertions unchanged. |
| `ghost_appears_only_at_the_end_of_an_idle_draft_and_prefers_the_newest_entry` | 2331 | Helper | Busy draft still excludes “clair” from row 1 at 60; mid-line, idle and newest-entry checks remain. |
| `multiline_ghost_wraps_inside_the_box_and_fits_the_width` | 2366 | Helper | Multiline history suggestion after “start” still fits 8, 12 and 30; cursor remains within rows. |
| `long_pastes_collapse_and_expand_on_submit_short_pastes_stay_literal` | 2383 | Helper | Same row 1 at 60 must show `[Pasted text #1 +25 lines]`; submission expansion and short paste unchanged. |
| `menu_detail_never_overflows_tiny_widths` | 2976 | Helper | The only inline check moved: every `/mod` detail row still fits 8, 9, 14 and 20. |
| `menu_and_search_rows_never_exceed_any_width` | 3300 | Helper | Both slash menu and wide-history search still exercise every width 0–60, plus search cursor bounds. |
| `busy_empty_input_explains_steering_without_changing_submission` | 3453 | Helper | Busy empty rows still fit 8–120; cursor, steering hints and submission checks remain. |
| `chooser_rows_fit_every_width_in_both_glyph_sets_and_the_cursor_stays_on_the_draft` | 3757 | Helper | Queue and draft choosers still fit 0–120 in both glyph sets, retaining cursor checks. |
| `the_band_send_choice_is_its_own_panel_with_whole_labels_at_every_width` | 3877 | Helper | Same busy Enter on “a new direction”; both glyph sets at 38, 60 and 100 still require row fit and complete labels. |
| `chooser_direct_picks_use_digits_and_letters_reach_the_draft` | 4419 | Extended | Ctrl+Enter and 2 redirect, 4 goes independent; checks both explicit lanes and now drains Auto expecting empty. Queue emptiness and non-pick draft edits remain. |
| `arrow_navigation_selects_each_intent_without_mixing_routes` | 4456 | Table | 0–3 steps still map to Auto, Redirect, AfterTurn and Independent; checks all three immediate lanes plus deferred delivery. |
| `busy_send_preferences_use_existing_routes_without_learning_from_choices` | 4490 | Table | Choose and Redirect expect redirect, others their own routes. Hints, follow-up and next draft still checked. Auto now drained before rather than after explicit lanes. |
| `session_controls_focus_is_rebindable_and_never_consumes_the_draft` | 4602 | Helper | F1 still requests StatusFocus; controls and full view fit 0, 1, 7, 8, 20 and 80 with draft intact. |

## `crates/dial-ui/src/ui/overlay/models/tests.rs`

`assert_handled` (188) sends the same input once and asserts `OverlayEvent::None`; it does not just discard the event. Helpers at 140–185 retain named role lookup, global catalog with main role, availability override, downloads entry and drawing context. Each row identifies the formerly inline no-event checks.

| Archived test | Active line | Classification | Evidence |
| --- | ---: | --- | --- |
| `provider_browsing_keeps_role_assignment_and_cancel_destination` | 272 | Helper | Esc on small-role lm-studio branch returns None; Roles cursor 1 and alternate assignment remain checked. |
| `embedding_available_model_offers_only_the_embedding_role` | 302 | Helper | Same available nomic-embed fixture; Ctrl+A returns None, chooser contains only embedding and Enter assigns it. |
| `roles_navigation_clears_hidden_search_and_allows_clear` | 442 | Helper | After q, Tab, Up clears search, Enter returns None; Down and x still clear small. |
| `empty_catalog_still_allows_roles` | 589 | Helper | Default empty discovery, Tab, Up, Enter still yields None and list focus. |
| `lora_verification_uses_highlighted_local_model_without_assigning_it` | 977 | Helper | F6 on substituted remote row still yields None, distinct from local verification. |
| `unavailable_models_refuse_with_a_visible_reason` | 1279 | Helper | Both Enter refusals and Ctrl+A still yield None; unavailable reason, error color, unreachable reason and absent chooser remain checked. |
| `ctrl_a_opens_the_role_chooser_and_assigns_that_role` | 1312 | Helper | Esc still yields None on chooser cancellation; assignment branch unchanged. |
| `roles_view_lists_roles_picks_models_and_clears` | 1346 | Helper | Enter, Esc and both Delete no-event checks remain alongside role picking and clearing. |
| `empty_states_explain_themselves` | 1461 | Helper | Down after provider prompt and Enter in empty embedding and Other views still require None. |
| `get_models_short_panel_shows_recommendations_before_any_input` | 1614 | Helper | Enter on initial recommendations still yields None; idle fixture stays idle and reports downloads unavailable. |
| `typing_in_get_models_edits_its_query_and_never_starts_a_download` | 1649 | Helper | Each character of qwen still yields None; exact query, idle, untouched model search and no refresh remain. |
| `enter_on_an_embedding_catalog_row_asks_for_its_setup` | 1661 | Helper | First Enter on unserved embedder still yields None; Down then Enter requires setup for the first catalog entry. |
| `switching_groups_keeps_a_running_download` | 1679 | Helper | Left still yields None while switching away from an active download; running-state checks remain. |
| `model_tabs_use_right_and_tab_while_left_returns_to_groups` | 1749 | Helper | Left, Up and Down still yield None during group navigation; Right and Tab checks unchanged. |
| `get_models_escape_returns_to_groups_then_closes` | 1777 | Helper | Initial Esc, Up and Down still yield None, distinct from closing Esc. |
| `get_models_escape_clears_query_before_returning_to_groups` | 1793 | Helper | After q, both Esc presses yield None: first clears query with list focus, second focuses groups. |
| `f2_cycles_the_show_filter_and_escape_resets_it_before_closing` | 1846 | Helper | Filter-reset Esc still yields None before close; F2 cycle preserved. |
| `direct_role_picker_reuses_role_filters_and_cancel_destination_without_assignment` | 2392 | Helper | Esc yields None for memory, embedding and image; each returns to Roles without changing main. |
| `ctrl_d_is_offered_on_downloaded_local_models_in_the_model_lists` | 2552 | Helper | Ctrl+D on stale local path still yields None with no pending deletion and a refusal reason. |
| `a_delete_shows_what_it_removes_and_needs_an_explicit_confirmation` | 2581 | Helper | Esc cancellation and Enter confirmation both yield None; missing store still reports failed deletion. |
| `detail_focus_has_a_terminal_safe_key_and_never_navigates_or_assigns_models` | 2683 | Helper | Down, PageDown, End, Enter and Esc still yield None in details; model cursor and scroll checks remain. |
| `picking_a_model_with_thinking_levels_asks_for_the_level_first` | 2916 | Helper | Esc from thinking selection still yields None; level and assignment checks remain. |

## `crates/dial-ui/src/ui/overlay/providers/tests.rs`

Provider-specific variants became `OverlayEvent::Auth { id, action }`. These rows compare emitted actions and payloads, not downstream authentication effects.

| Archived test | Active line | Classification | Evidence |
| --- | ---: | --- | --- |
| `pending_chatgpt_login_can_be_cancelled_explicitly` | 476 | Adapted | ChatGptCancel becomes Cancel with explicit chatgpt id on pending login. |
| `chatgpt_actions_use_account_login_and_never_the_api_key_editor` | 540 | Adapted + extended | ChatGPT login still has no client id; sign-out maps to RemoveAccount for oaiapp_7. Adds re-login with that client id and AuthLogin debug label. |
| `openrouter_login_is_offered_only_for_its_canonical_endpoint` | 752 | Changed label | Canonical endpoint still emits openrouter login without client id and proxy stays excluded. Exact debug string changed from OpenRouterLogin to AuthLogin. |
| `anthropic_subscription_sign_in_starts_browser_oauth` | 797 | Adapted + extended | Anthropic login now requires anthropic id and no client id; additionally checks sign-out enters confirmation without emitting an event, then emits SignOut. |
| `oauth_signout_uses_grant_presence_not_selected_api_status` | 1434 | Adapted | Menu still lacks sign-out without a grant and offers it with an account; Enter must emit SignOut for the flow id. |
| `oauth_accounts_submenu_selects_and_removes_one_account` | 1512 | Adapted | Accounts submenu still selects b and removes a; new action and event patterns retain key checks and emitted flow ids. |
