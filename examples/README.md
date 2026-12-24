# Examples and evaluation

Run commands from the repository root. These are source inputs, not generated release reports.

| Directory or example | Purpose |
| --- | --- |
| [workflows/](workflows/README.md) | Reusable workflow packs and their invocation examples. |
| [skills/](skills/) | Example agent skills, with instructions in each skill's `SKILL.md`. |
| [clients/rpc-v1.jsonl](clients/rpc-v1.jsonl) | Sample RPC client messages; see [RPC/ACP](../docs/rpc-and-acp.md). |
| [benchmarks/](benchmarks/README.md) | Evaluation suites, graders, scripted regression probes and committed fixtures—not just user demos. |
| [replay_scheduling.rs](replay_scheduling.rs) | Read-only grouping comparison: `cargo run --locked --example replay_scheduling -- WORKSPACE SESSION.jsonl`. |
| [runtime_baseline.rs](runtime_baseline.rs) | Runtime overhead measurement: `cargo run --locked --example runtime_baseline -- target/runtime-baseline.json`. |
| [loop_probe.rs](../crates/dial-llm/examples/loop_probe.rs) | Inspect or replay a saved loop record; see [benchmarks](../docs/benchmarks.md#finding-out-why-a-model-loops). |
| [snapcompact_demo.rs](snapcompact_demo.rs) | Synthetic visual frames: `cargo run --locked --example snapcompact_demo -- scratch/snapcompact-preview`. No model or private sessions. |

Crate-owned examples stay beside their owners: the [UI gallery](../crates/dial-ui/examples/ux_gallery.rs)
uses `cargo run -p dial-ui --example ux_gallery`; the
[workspace-copy benchmark](../crates/dial-core/examples/workspace_copy_bench.rs) belongs to `dial-core`.

Keep generated reports/captures under `target/` or `scratch/`; use the ignored `benchmarks/`
workspace for retained benchmark runs, datasets and environments. New source suites and fixtures
under `examples/benchmarks/` should stay visible to Git. Do not delete fixture files as output:
CI, integration tests and benchmark suites consume them at their current paths.
