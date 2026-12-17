# Standalone legacy alias: audit disposition

**Input restored; implicit loading superseded for this case.** The original test in
`aee5f63b^:tests/integration/agent.rs` sent `search_web(search_query)` alone, then
`web_search(query)` for the same search. `standalone_legacy_alias_and_canonical_retry_respect_the_deferred_policy`
in `tests/integration/agent/tool_catalog.rs` restores that sequence without a `tools.load` call.
The explicit same-batch load and alias retry remain independently tested.

- Default harness: the eligible alias resolves against the catalog. One canonical approval
  precedes sandbox network denial. The unchanged canonical retry hits the failed-operation
  retry barrier, not a second approval.
- Restricted harness: neither spelling is offered; both are refused before approval.

Neither path pins the schema. This follows the first-attempt deferred tool change in `CHANGELOG.md:409`
and `crates/dial-agent/src/agent/run/turn/step/admit.rs:45–140`: a standalone alias can
prepare a schema retry only when direct resolution fails and the fallback conditions hold.
This test does not claim coverage of that fallback for other tools.

On macOS, `cargo test --locked --offline -j4 -p dial --test integration legacy_alias -- --test-threads=1`
passed both tests with an isolated target and `CARGO_PROFILE_TEST_DEBUG=0`.
