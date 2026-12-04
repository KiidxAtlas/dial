# Ideas

## 1. Working-set context with exact retrieval

**Status:** Proposal; not implemented or benchmarked.

### Goal

Reduce repeated input tokens during long agent sessions without losing the exact evidence needed to complete a task correctly.

### How it would work

Keep two separate representations:

- **Full session record:** retain exact tool results, source snapshots, commands, and outputs within existing storage and permission boundaries.
- **Model-facing working set:** send the material useful for the next decision, with explicit references to retained content omitted from the request.

For example, a large build log could initially appear to the agent as:

```text
Build failed: exit 101.
2 compiler errors. Diagnostics shown below.
Full output retained as log:27; additional content omitted.
```

The agent could retrieve specific ranges of the full log when necessary. The reference above is illustrative, not a proposed final API.

Use deterministic extraction and structured tool output where available, rather than adding an LLM call to summarize every result. If important sections cannot be identified reliably, preserve more output and clearly report omissions.

### Context that should stay visible

- User requirements and permission boundaries.
- Unresolved failures and relevant diagnostics.
- Current decisions and their supporting evidence.
- Recently used source ranges, especially code being edited.

Retain exact source snapshots, but mark them stale when the underlying file changes. A snapshot records what was read; it does not prove the current file contents.

### Latency and caching trade-offs

- Retaining output and selecting sections adds local processing overhead that needs measurement.
- Smaller model requests may reduce input processing time.
- Retrieving omitted information can require another tool call and model round trip, potentially erasing the savings.
- An additional LLM-based context manager would add inference cost and latency; avoid it in the initial version.
- Rewriting earlier conversation content can disrupt prompt-cache reuse. Preserve a stable prefix where possible and avoid frequent small evictions.

Prefer compact tool results from the start over inserting a huge output into the conversation and rewriting history later.

### Initial experiment

Start with large build, test, and search outputs rather than arbitrary conversation history. Keep commands, exit statuses, result counts, relevant diagnostics, and explicit omission notices visible. Retain full output for exact retrieval. Do not hide failures or imply that partial output is complete.

Only extend this to older source ranges after measuring whether retrieval behavior remains reliable. Reuse existing context and artifact owners rather than introducing a parallel storage pipeline.

### Evaluation

Compare against the current behavior using equivalent tasks and model settings. Measure:

- Total billed input and output tokens, including extra retrieval turns.
- End-to-end task completion time and time to first response.
- Retrieval frequency and extra model round trips.
- Prompt-cache reuse where observable.
- Task success, missed constraints, and stale-evidence mistakes.

**Success criterion:** lower total cost without reducing correctness or increasing total task completion time unacceptably. Token and latency improvements remain hypotheses until measured.
