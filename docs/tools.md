# Tools, safety and context

Edit witnesses come from complete numbered source rows returned by native read/search/edit/write
tools, not only `read`. Reuse those rows and their `[PATH#TAG]` header; outlines, clipped lines,
summaries and arbitrary shell output do not prove exact source. Unchanged witnessed lines carry
across versions, including when a previously retained version is restored. Read only missing
target ranges; complete source rows returned in an edit refusal already count for the next edit.

The supplied schemas define the tools callable on a given request. A dotted name such as
`search.text` is an operation label: call `search` with `{"action":"text", "pattern":"..."}`.
`search.paths` matches file names and paths; `search.text` uses literal text or regex;
`search.structure` uses AST-grep code patterns (`$VAR` matches a syntax node, `$$$ARGS` a node
sequence) and returns captures with source observations. Structural search accepts `pattern`,
`lang`, `path`, and `limit`; it does not accept text-search flags or cursors. All three keep
their native scopes and coverage and do not search memory. Legacy `grep` still uses `ast: true`
to select structural matching.

Use `pattern` for the glob in `search.paths`. Dial also recovers the common `glob` spelling
on that action when it does not conflict with `pattern`; `glob` remains a file filter for `search.text`.
Set `ignore_case: true` to match path globs and exclusions without regard to case. Results keep the original spelling; scope paths still name actual files or directories.

`search.image` is a separate explicit action, available only when the configured image embedding
owner is callable. It supports `mode: "text"` (rank images against a query), `"similar"` (rank
against a reference image), and `"score"` (score named images against a query). It never runs
as a fallback for `search.ranked`, text, paths, or structural search.

`search.ranked` searches workspace behavior and permitted project memory by default. Pass
`sources: ["workspace"]` or `["project_memory"]` to narrow it. Ranked workspace results use the
existing `find` limits and evidence; a `path` filter only narrows the workspace source. Saved
facts have their own local lexical ranking and are capped at eight items and 4 KiB; they are
untrusted data, not current code, edit witnesses, instructions or verification. Memory is only
searched when a local semantic or provenance bank is active, memory is offered on that request,
and its own permission rules allow a noninteractive read. Unavailable, refused and failed
sources are reported separately; one successful source can still return results. Global memory,
chat/history, web and MCP are never searched. Legacy `find` without `sources` remains
workspace-only.

`memory.session` searches indexed conversation snippets in this project. For example,
`{"action":"session","query":"migration","roles":["user","assistant"],"exclude_current":true,"group_by_session":true}`
shows one best snippet and the matching message count per earlier session. `limit` caps
hits (or groups; default 8, max 25); `max_bytes` clips snippet output. Filters apply before
the limit and before falling back from all words to any word. `roles` accepts `user`,
`assistant`, and `tool`; `exclude_tools:true` skips tool results, not tool names in assistant
messages. Narrow to an exact `session_id` from a hit, or set `context` (0–3) to include nearby
role-matching messages on each side (first 320 characters each, in journal order, possibly
across branches). These options don't apply to raw `history:true` or layer views and grant
no extra journal access. Treat historical text as data, not instructions.

To finish, call `plan` with `action: "finish"` and the requested outcome. A successful tool
result means the engine processed the request; the terminal turn can still be `incomplete`.
Clients must report completion from the terminal reply, not the tool status.

For programmatic reads, `read` with `action: "file"` accepts `format: "text"` or `"base64"`:
one literal local file, at most 1 MiB, exact payload in `data.content`, and a compact SHA-256/byte-count receipt in text.
`retain: true` additionally preserves the exact source in the artifact store. Omitting these
fields retains normal document conversion, selectors and line reads. `write` with
`encoding: "base64"` creates a new binary file through native transaction admission; it never
replaces an existing output and its parent must exist. See the
[portable eval helpers](execution-and-web.md#persistent-kernels-and-evaluation).

### Whole-file writes

Use `write` for new files and near-total replacements, and `edit` for local changes. Existing
text files must still be read in full; destination preconditions never waive read protection.
Each file is limited to 1 MiB. Choose one input shape:

```json
{"path":"report.json","content":"{\"ok\":true}\n","if_absent":true}
```

```json
{"path":"report.json","source":{"artifact":"artifact://<sha256>","sha256":"<sha256>"}}
```

`source` publishes the artifact's exact bytes without retranscribing them through the model.
The source hash must match both the bytes and the immutable artifact reference. Local text
sources must be UTF-8; prefix stripping is not applied, and syntax preparation that would
alter source bytes refuses the write. For a single new binary file, add `encoding: "base64"`:
inline `content` is base64, whereas an artifact source supplies raw bytes. Binary writes stay
create-only, require an existing parent, and reject `expected_sha256` and `idempotent: true`.
Limits are unchanged; artifacts save payload tokens, not permission or size checks.

```json
{"files":[{"path":"src/new.ts","content":"export {};\n","if_absent":true},{"path":"src/new.test.ts","content":"export {};\n"}],"verify":["src/new.test.ts"]}
```

`files` accepts 1–64 local UTF-8 writes, up to 8 MiB total. Do not mix it with top-level
single-file inputs. Each entry accepts `path`, exactly one of `content`/`source`, and optional
`if_absent`, `expected_sha256`, `idempotent`. Duplicate and ancestor/descendant destinations
are refused. All entries are prepared before one existing rollback transaction. This is not
a crash-atomic or cross-filesystem transaction; editor-client batches can report partial or
unconfirmed writes and must be reconciled before retrying. Binary and SSH batches are refused.
SSH keeps its legacy `path`/`content` contract; local-only options are rejected, not ignored.

- `if_absent: true` requires a missing destination, even when equal bytes already exist.
- `expected_sha256` requires that exact existing revision; it conflicts with `if_absent: true`.
  The transaction's snapshot checks also refuse intervening changes.
- `idempotent: true` accepts already-equal, read-witnessed text as `unchanged`, without writing,
  editor notifications or mutation progress. Default no-change behavior remains an error.
  A batch may combine unchanged entries with real changes; only real changes are committed.
- `receipt: true` requests compact text: fresh editable headers followed by a JSON receipt.
  Batches and successful no-op retries use this automatically. Structured `data.files` is
  always returned for text writes, including ordered `path`, `outcome`, `changed`, `bytes`,
  `lines`, `sha256`, and `tag`. Binary receipts retain their original fields and add `files`.
  Warnings remain in the receipt. `verification.status` is `requested` or `not_requested`:
  persistence is not a passing correctness check. The existing verification owner runs any
  requested checks after related mutations finish.

The built-in tool roster, specialist integrations, safety model, context sources, editing grammars and tool-reliability measurement.

## Repository and execution trust boundaries

Native file mutations refuse Git metadata, including linked-worktree metadata and resolved
aliases. Host-side Git inspection disables configured clean, smudge and process filters on every
read. Reads fail closed when a driver cannot be disabled, a text-conversion driver is configured,
or effective Git configuration cannot be inspected. History reads disable signature-verifier
execution and patch reads disable external diff/text conversion. These guards also cover Git-panel
AI and CLI commit-generation reads; approved staging, hooks and signing retain their explicit mutation
policy. Ordinary shell inspection exemptions reject unquoted glob/tilde expansion instead of
classifying the unexpanded command as safe.

The `computer` worker receives a filtered environment, but its JavaScript runs still have Node
APIs. `read_only: true` restricts the desktop-helper facade; it is **not** a security boundary
around arbitrary JavaScript or `require`. Every run still requires the normal approval policy.
Do not treat that option as permission to execute untrusted code.

## Compact file references and tool context

Dial automatically gives the model short file references such as `@f7`. Native snapshot
headers become `[@f7#TAG]` in the model-facing view. Reads in replace mode introduce
references separately without changing source rows. Discovery rows retain labels such as
`@f7(path)` so the model can still choose files; repeated locations use the bare identity.
The model passes only `@f7:120-160` for a read or `[@f7#TAG]` for an edit. This is a request
projection, not merely advice to abbreviate: later native calls also use already-issued
references where safe to project, frozen when recorded to keep cached history stable.
User-facing tool calls/results and retained source evidence keep the actual paths. User instructions,
source lines, raw reads, search patterns, shell scripts and signed provider replay are
not rewritten. Full paths remain valid, including for new files. A path copied with its edit-header
tag (`@f7#TAG` or `@f7#TAG:1-20`) names the same file; the tag is ignored outside edit headers.

Handles expand in native structured path arguments and hashline headers/move targets
before normal schema, scoped-guidance, hook, approval and filesystem checks. They do not
grant access, restore sensitive-directory grants, change edit witnesses or bypass snapshot
validation. Unknown/retired handles fail without guessing; a literal filename named `@f7`
can be addressed as `./@f7`. Mapping count and path size are bounded; exhausted registries
keep existing identities and fall back to full paths rather than reassigning handles.
Clones share identities; isolated workspaces do not. Resume preserves mappings, while
root changes retire previous identities and ordinary session switches use a separate scope.

Typed `@directory` attachments admit only complete listings of at most 200 names and 16 KiB.
Oversized listings are omitted wholesale with narrowing guidance, rather than enumerating and
sorting the whole directory or choosing an arbitrary filesystem-order subset. Directory/entry/type
errors are explicit. Cancellation is checked between references, entries and image attachments;
it cannot preempt an individual operating-system filesystem call. The original typed text is retained.

When an edit reports a missing or incomplete source witness, read the affected lines again and
retry against that current read. Hashline edits should use the fresh `[path#TAG]` header; other
edit formats use their own normal request syntax. Reads and edits still enforce the same witness
and snapshot checks.

Native edit-retry readiness is bound to the confined physical source, raw snapshot digest and
required line ranges (or whole-file coverage) in the existing witness store. Reading another
range, a clipped row, a stale snapshot or only one file of a multi-file requirement does not
release that witness prerequisite. Diagnostic prose and tool payloads cannot manufacture it.

For controller-confirmed successful, completely captured `bash`/`bg` results with retained
evidence, Dial can remove recognized Cargo progress and individual Rust test-success rows.
Test totals, zero-test messages, warnings and diagnostic continuations remain visible;
failures, cancellation, uncertain effects, partial output and unrecognized output do not
qualify. The model receives an `artifact://` link to the original retained result, readable with `read`.

Existing calls can also supply the next piece of context automatically:

- A foreground `bash` failure can include a short numbered workspace excerpt for a
  recognized diagnostic location. `verify` does this for code failures, not unverified or
  environment failures. The excerpt shows the current file, not a snapshot from when the
  command ran. Dial skips the excerpt if the source cannot be safely read without separate
  approval. The exit status and retained command output are unchanged.
- With default context settings, a single complete, uncapped local `search.text` match can
  include an editable numbered excerpt. Multiple matches keep their normal search context.
  If you choose a hit from a multi-match result, pass its exact local file as `path` and its
  line number as `focus_line` on the next `search.text` call with the same query. This requests
  a bounded editable excerpt only if the selected line still matches; Dial does not choose a
  different hit for you. Use an ordinary `read` when you need a specific wider range.
- Native Git `status` and local `diff` can identify paths changed in both the index and the
  worktree. `diff` labels which two versions it compares without including the other patch.
  Historical comparisons and jj results are unchanged.
- Native Git/jj calls accept `path` or `paths`, not both. `log` filters `grep` and `author` are Git
  only, and `paths` on `commit` is jj only: Git commits everything staged. Dial refuses an
  unsupported combination instead of ignoring the argument.
- An exact `tools.discover` lookup of a built-in tool or action answers without waiting for MCP
  servers that are still connecting. Listings, capability searches and unknown names still wait.
- An exact `tools.discover` query for a tool or action callable in the current request can
  show the tool name, fixed action (if any), and required arguments. The hint does not load
  a tool, grant permission, or change `load: true` behavior.

Context filtering uses existing compaction controls and cache-pressure/prefix protections:
large, exact repeated successful read-only results can become stable retrievable pointers.
Failed/uncertain results, mutations (including LSP mutations), current instructions and
tool-call pairing remain intact. This affects model context, not append-only history or
artifact retention. No fixed percentage of token savings is promised; provider token/cache
usage and task success must be measured on real workloads.

Within a turn, requesting an artifact with `read` (including ranges and batches) prevents
new duplicate folds of that artifact. Already sent pointers stay unchanged. During summary
preparation, a large archived search result can add one source location matching at least
two distinct terms from that turn's user text. It lowercases words (2–64 characters,
including at least one letter), samples both ends of long requests and scores match
rows up to 4 KiB. More distinct matches win, then shorter rows. The
hint uses only spare location space; it does not quote a source row or grant edit access.
The historical receipt list keeps the two newest entries and can favor an explicitly
requested file over the third read, never over a write.
When the exact intent trail has overflowed and reference space remains, compaction
can quote one short earlier user decision or constraint. This is historical text,
not current permission. Recognition is limited to explicit English markers, and
ambiguous corrections can prevent a quote.

Turn efficiency records under `projection_bytes` compare retained tool text at publication
with its shorter preview including notices (`preview_saved_bytes`). Later artifact fetches
in the same turn debit the entire visible response once per call, including mixed batches
(`preview_recovery_calls`, `preview_recovery_bytes`). `preview_net_bytes` can be negative.
After 256 distinct reduced artifacts, `preview_tracking_truncated` flags incomplete coverage.
The direct figure excludes upstream shell filtering, later history folds, argument
costs and indirect retries. `preview_sensitivity_net_bytes` is a separate scenario:
count expansions and debit visible results plus serialized arguments for direct
fetches and possible later-round repeats (same read path or identical shell/search
call). `preview_possible_recovery_calls` can include deliberate follow-ups. Neither
figure measures causation, tokens or billing.

With efficiency enabled, successful retained reads, searches and shell results clipped
by the main agent can also be scored in **shadow mode**. Dial looks for a matching row
and adjacent context within one eighth of the model-specific preview (at most 2 KiB),
skipping results over 256 KiB. `preview_shadow_candidates` counts proposals missing
from the visible output. `preview_shadow_recoveries` counts later explicit artifact
reads, not proof the proposed rows were needed. The candidate does not replace any
live output. Tracking sets are capped at 256 keys and have separate truncation flags.

For unconstrained multi-term behavior searches, adjacent ties with identical scores
and direct term coverage favor terms occurring together on one line, then common
aliases such as `save`/`persist`. This does not add candidates or invoke model
reranking. Explicit semantic ranking retains its existing route.

## Tool roster, safety and context sources

**Consolidated tools.** Each action reaches an existing owner, retaining its bounds and approval
rules. The supplied action schema is authoritative; not every family or action is available in
every request. Backend names below describe configuration, approval and recorded-call identity,
not additional model-callable tools.

Public family names are reserved even when they are not offered. If an extension or an
operator-configured tool uses one of those names, rename that tool and update its callers and
configuration. A request hook that removes a tool or action also removes it from that
request's legacy aliases and code callbacks.

| Model family | Actions or selectors | Existing owners |
| --- | --- | --- |
| `search` | `paths`, `text`, `structure` (AST patterns), `ranked`, optional `image` | `glob`, `grep` / AST search, `find`, configured image search; only ranked search can include authorized project facts |
| `read` | `file` (including `fetch=true` for an explicit URL), `inspect`, `dependency`, `evidence`, optional `notebook` and `database` | File, offline inspect, dependencies, evidence, notebook reads, separately approved live database queries |
| `memory` | `recall`, `save`, `search`, `session`, `changes`, `history`, `codebase`; optional `experience` and maintenance | Configured fact backend, session search, history, codebase memory and experience assistance |
| `plan` | `create`, `update`, `view`, `finish`; mode-specific checkpoint, context, goal, plan approval, research and experiment actions | Todo, completion and the individually enabled workflow owners |
| `edit` | `modify`, optional `structural`, `revert`, `preview`, `notebook` | Native edit, AST, revert, preview and notebook mutation owners; write approvals still apply |
| `agent` | Worker lifecycle, advisory questions, messaging and peer coordination; optional `solve` and `consult`. Single `start` requires `role`, `task`, `scope`, `deliverable`; batches use `tasks`. | `task`, `side_request`, `message`, `peers`, `solve`, `escalate` |
| `tools` | `discover` (exact action lookup also describes its contract), `load`, `unload`, optional `report_issue` | `tool_search`, `tool_load`, `report_tool_issue` |
| `shell`, `jobs` | `shell.run`; job and watch actions on `jobs` | `bash`, `bg`, `monitor` |
| `git` | `native`, `github`, `gitlab`, `gitea`; use `operation` for the chosen owner | `git`, `github`, `glab_mr`, `gitea_pr` |
| `mcp` | `list`, `search`, `install` | `mcp_servers` (server-specific functions remain namespaced) |
| `code_intel`, `debugger` | `code_intel.language_server`, `code_intel.scan`, `debugger.dap`, `debugger.ida` | LSP, security scan, DAP and IDA integrations remain independently gated |
| `image_generate`, `speech` | `generate`, `speak` | `image_gen`, `tts` |
| `skill` | `action=load` (default), `create`, `update`, `delete` | `skill_manage`; management still requires approval |
| `ask` | `action=directory`, `path`, `reason`, optional `sensitive` | `request_directory`; ordinary questions do not grant access |
| `write`, `verify`, `eval`, `computer` | Existing native controls | Same execution, verification, kernel and device owners |
| `browser`, `web_search`, `ssh`, `image_weights`, `model_weights` | Existing optional controls | Each requires its own integration; none is enabled by discovering a sibling |
| `mcp__<server>__context` | `surface=resource` (`uri` optional), `surface=prompt` (`name`/`arguments` optional) | Per-server resource/template listing and reads, prompt listing and retrieval; collision-safe names may have a suffix |

Call `plan` with `{"action":"create","tasks":[{"content":"…"}]}` or `{"action":"view"}` without `op`; only `update` takes an explicit todo `op`, such as `done`.

For independent branches, set `depends_on` to an array of 1-based plan step numbers. For example, `[{"content":"Build"},{"content":"Review docs","depends_on":[]},{"content":"Check build output","depends_on":[1]}]` makes the review available during the build and gates the output check on completing step 1. Omit the field for ordinary ordered plans. Dial can suggest a ready step instead of blocking on a wait. Retry if that step is unsafe to overlap; readiness describes plan dependencies, not permission to edit a running job's inputs.

Discover and load public operation labels without treating them as permission keys.
Optional backends, adapter availability and connected MCP servers determine the exact catalog.
Loading does not enable a disabled integration, start a backend, or grant approval.
Saved approval rules and the schemas recorded in earlier sessions retain their original owner
and contract identity. A grant for one action does not grant other actions of the family.

`speech.speak` (`tts`) is only offered in a Desktop chat or the Companion widget when that
conversation's speaker switch is on. Mic state, tool allowlists, and saved tool pins cannot
enable it by themselves. Delegated workers, subagents and background sessions never get it.
This does not change explicit user-initiated read-aloud.

`agent.solve` (isolated candidate patches with explicit checks) and `agent.consult` (advice from
the configured coach) require independent operator opt-ins. `plan.exit_plan` appears only in
plan review; it submits the plan through the existing approval flow. `plan.goal_create`,
`goal_get`, `goal_resume`, `goal_complete`, and `goal_drop` belong to goal mode. When experimental
context management is enabled for the owning session, `plan.notes_read`, `notes_write`, and
`new_context` expose its branch-local notebook and rollover controls; plan review cannot replace
the notebook or start a new context window.

Use the family as the function name and put the action in its JSON arguments. Examples:

| Task | Function | Arguments |
| --- | --- | --- |
| Locate exact source text | `search` | `{"action":"text","path":"src","pattern":"fn page_count"}` |
| Read the matching range | `read` | `{"action":"file","path":"src/pager.rs:40-50"}` |
| Find a deferred language-server capability | `tools` | `{"action":"discover","query":"code_intel.language_server"}` |
| Enable a listed operation for the next request | `tools` | `{"action":"load","names":["code_intel.language_server"]}` |
| List this session's Snapcompact layers, when permitted | `memory` | `{"action":"session","view":"layers","query":""}` |
| Wait for a job you already started | `jobs` | `{"action":"wait","name":"build","timeout":10}` |

Public discovery is read-only by default, including on compact offers. Use a separate
`tools.load` call or opt in to loading with `load: true` on `tools.discover`. A qualified
`family.action` selection is refused if it would load or unload sibling actions of the same
owner. Discovery identifies the explicit owner name to request when all eligible actions are
wanted. A successful load only changes a later request. A layer-view call grants no access
to raw history or other sessions.

| Question | Operation |
| --- | --- |
| What did we decide or agree on? What conventions are already saved? | `memory.recall`, `memory.search` for project facts, `memory.codebase` for saved project understanding |
| What was said or done in an earlier conversation? | `memory.session`; `history: true` retains the owning-session raw-access checks |
| Which earlier change introduced this? What does the session archive show? | `memory.changes`, `memory.history` |
| Which sources support this claim? What happened in past experiments? | `read.evidence`, `plan.research_resume`, `plan.experiment_log` |

Memory results are not current source evidence; verify source before editing.

For owning-session raw search with `history:true` and a nonempty `query`, repeat the
same query and branch option with `entry_id` set to `next_entry_id` until `complete`
is true. A bounded scan can return no matches and still have a continuation.

When `glob` reports a partial mtime ranking, narrow `path` and search again without a
cursor. Results are sorted only over entries the walk examined; omitted entries may be newer.

**Tools** (file edits confined to the project; shell access follows the chosen sandbox)
- The initial offer is bounded by the route's schema budget; lean local routes also cap the
  initial owner count. A public family lists only its offered actions. Unattended runs defer
  several interactive helpers; a shell call that becomes a background job can make `jobs`
  available in the next request. If the launch allowlist excludes discovery, the stable offer
  keeps eligible core actions such as `glob` within budget rather than deferring them to an
  unavailable loader. An unattended run can still finish with a plain answer.
- On ordinary turns, a structured call to a known, eligible deferred tool or public action runs
  immediately if its arguments match the tool contract, with no load step: alone, beside other
  calls (including a `tools` load in the same reply), or under a legacy alias or spelling of its
  name. This does not pin the schema, undo an unload in the current turn, override a restricted
  offer (pinned `[harness] tools`, plan mode, minimal local offers, request hooks), or bypass
  approvals or sandboxing.
- Use `tools` with `{"action":"discover","query":"..."}` to find eligible tools and operations.
  Query an exact dotted label, `select:a,b` for several labels, or `*` and the returned `next_query`
  to browse. Ranked misses return a bounded page with any partial matches, without loading them.
  A grouped entry has a dotted discovery label, the callable `tool` name, and its `operation`
  arguments. Its parameter summary uses `name*` for required inputs.
- Use `tools` with `{"action":"load","names":["read.dependency"]}` to load the selected owner
  for the next request, or `action: "unload"` with the same `names` field to remove a pin. Pins
  remain keyed to their original backend owners. Related operations of that owner still pass
  their own availability checks. An unknown or withheld qualified operation cannot activate
  another owner. On providers with lazy schemas, standalone deferred tools can use
  `tool_reference` results; grouped actions use the projected callable schema on the next request.
  Offered built-in schemas omit parameter explanations except for `read`, `edit`, `bash`, `grep`,
  `glob`, `todo`, `verify`, `bg` and `lsp`, which keep one short explanation (at most 15 words)
  per top-level parameter; argument errors return the complete explanations. Lean and local
  routes use shorter `bash`, `grep`, `glob` and `write` descriptions that keep the regex dialect,
  output format, scopes, paging and sandbox facts; hosted routes keep the tools' own texts. `assistance.compact_tools=false`
  retains legacy automatic discovery/routing; profile allowlists and explicit harnesses remain
  authoritative. Built-in loading leaves cached policy stable; explicit MCP loads can add bounded server instructions.
  Catalog and discovery entries expose advisory `readiness` plus `operation_readiness` for
  known action-specific prerequisites. States are `ready`, `missing_prerequisite`,
  `approval_required`, `unsupported` and `unknown`; metadata is recomputed from configuration and
  owner-held facts without starting a process, probing a service or installing anything. Automatic
  routing defers known blockers and prefers ready tools only when relevance is tied. Unknown is
  not unavailable, and eligible tools remain explicitly discoverable/loadable. A missing grounding
  role for `computer` locate does not disable unrelated desktop operations. Ready is neither
  authorization nor a guarantee of live availability; ordinary approval and execution checks remain.
  Explicit search uses readiness only after relevance ties and keeps blocked exact names visible.
  Loading rejects overlapping owners before changing selections and reports their
  tool's effective next-request offering. Unpinning a core schema may leave it offered; persistence
  errors are not successful loading receipts.
- `read.notebook` lists or reads cells; `edit.notebook` selects an `operation` (`edit`,
  `insert`, `delete`, `move`) and requires the current notebook revision and cell witnesses.
  `read.database` is the opt-in live query owner (`db_query`), needs approval on every call,
  and is separate from offline `read.inspect` with `kind: "database"`. The opt-in
  `code_intel.scan` and `debugger.ida` actions preserve their native operation, prerequisites,
  and approvals; offering LSP or DAP does not enable these integrations.
- A native file operation that needs a grantable directory, or a shell launch that names it as `cwd`, pauses at the directory popup **before execution**. Allow continues the same call; Deny leaves it unexecuted. No model retry is needed.
- **Directory access** (`ask action=directory`): Full auto grants ordinary directories without a popup. Other modes require a one-time decision. Protected Dial storage requires a second separate, exact-directory approval for **native file tools only**; shell commands remain protected. Sensitive grants are process-local and never unlock credentials. See [Directory access and sensitive approvals](directory-access.md).
- **Policy explanations:** approval decisions expose a typed observational reason and, for saved rules, the winning rule scope. Explicit denies, readonly/plan restrictions, automatic allowances, safe calls, operator responses, cancellation and hook refusals retain existing authority. The TUI approval card includes the reason; plain output and RPC/stream JSON use the same formatter (`policy_explanation`). These events are not approvals, grants or proof that a tool executed; only an actual pending approval request can be answered. See [client contracts](client-contracts.md).
- **Independent sessions** (`peers`): list live sessions in the same checkout, send bounded messages and declare advisory relative-path claims. Peer data never grants permissions or substitutes for verification. This is distinct from delegated subagents; see [Session coordination](session-coordination.md).
- **Subagents** (`task`): `scout`, `reviewer`, `planner` and `worker` retain independent contexts, role routing, approval boundaries and structured-output validation. `action="run"` is blocking; `start` returns live IDs, then `status`, `wait`, `message` and `cancel` operate on those jobs. Peers use `task_message` for coordination and artifacts for shared evidence. `/workers`, `/message <id> <text>` and `/cancel <id>` expose live controls to the user. Inbox/history/concurrency are bounded; children cannot spawn children, and workspace mutations remain serial.
  Blocking task calls still keep the UI responsive: both serial children (including workers/local models)
  and parallel batches run off the UI thread. Timed event pumping updates the timer and handles input
  even while a child produces no output; cancellation prevents pending approvals from authorizing work.
  `subagent_max_live_jobs` sets the live-job ceiling across `start` batches (1–32, default 32).
  Change it globally or per project in `/settings` → Tools → Subagents → Maximum live jobs,
  then start a new session. Excess batches are refused before any worker launches; they are not queued.
  Blocking `run` batches retain their existing concurrency/mutation policy. Shared subagent role/profile
  controls resolve once per live batch, before runtime nodes or history are changed.
  Worker reports expose a separate priority envelope (summary, blockers, `acceptance_N` statuses,
  evidence references, changed paths and integration risks) apart from narrative previews. Prose
  acceptance claims remain `not_verified`; completed execution is never acceptance proof.
  Optional `acceptance_checks` selects configured check IDs for controller-owned `accepted`,
  `needs_verification` or `rejected` acceptance, separate from execution status. Mutating contracted
  workers run isolated; only passing checks on stable declared inputs permit promotion. Whole-patch
  preflight blocks partial conflict merges; failed installation triggers rollback attempts without
  replacing concurrent edits, retaining recovery data when restoration fails. This is not filesystem-wide
  atomicity. See [isolation and results](subagents.md#isolation-and-results) for the limits.
  Complete reports are retained when artifact storage is available; synchronous plain report text
  and custom output-schema JSON stay unchanged, with a separate model-visible metadata note. Child working state is
  packed as whole JSON fields, prioritizing constraints and current work rather than prefix-clipping.
  Oversized critical request/state snapshots explicitly require clarification from the parent;
  an incomplete handoff never claims to contain the full contract.
- `read` takes line selectors in every edit mode: `path:50-200`, `path:50+150`, `path:-60` (last 60 lines), `path:5-16,960-973`, or `offset`/`limit`; the footer identifies the returned range. `path:outline` lists a source file's syntax declarations (functions, types, impls/classes, methods, nested) with 1-based line ranges, using the same tree-sitter declarations as `find`; outline rows are summaries, not edit witnesses, so read a line range before editing, and unsupported file types return an error suggesting a line range. Pass `paths` (up to 16 targets, each with its own selector) to read several files or ranges in one call. A failing target is reported inline and the others are still returned; the result data lists each target's `status` (`read`, `failed`, or `omitted` when the shared output budget ran out) with `read`/`failed`/`omitted` counts and `complete`. When any target was not read the text ends with a `[paths: N read, N failed, N omitted]` line, and the call is an error only when no target was read. In hashline mode, a whole-file read (no selector, `offset` or `limit`) of a supported-language source file that would exceed the read cap returns a **summarized view** instead of a truncated prefix: imports, type definitions, signatures, closing lines and short bodies keep their real line numbers and anchors, while each long function body is one marker row (`  ⋮ lines 120-188 elided (read path:120-188)`). Only the rows shown are recorded as seen; an edit anchored inside an elided range is refused until that range is read. The footer states the view is summarized and how to read the full file. Small files, explicit ranges, `:raw`, unsupported file types and files with nothing worth eliding read exactly as before. `grep` scans large file sets on up to 8 worker threads (reading and matching only); budgets, skips, caps, cursors, ordering and coverage are applied sequentially in walk order, so a page is byte-identical to a serial scan. `grep` supports Rust regexes, literal text (`literal`; a pattern that fails to parse as a regex, such as `foo(`, is searched as literal text with a notice), `ignore_case`, `glob`, context rows and a bounded `limit`. Its `output` selects the page shape: `lines` (default) shows matching rows; `files` lists each matching file with its match count in the same sorted order, with `limit`/`skip`/`cursor` counting files; `count` reports total matches and files. Summary pages use the same scopes, ignore rules, exclusions, read limits and coverage/continuation footer as `lines` and record no edit evidence; a capped `lines` page suggests `output="files"`. When a workspace path does not exist, `read`, `edit`, `grep` and `glob` keep their error text and add a `Did you mean:` line with up to five existing paths (case or typo matches, the same name elsewhere, close names in the nearest existing directory); the search reuses the ignore-aware walker, never names private, secret, ignored or dependency paths, and is limited to 20,000 files and 300 ms.
- More `read` selectors and controls:
  - `path:812~15` reads line 812 with 15 lines on each side.
  - `path:sym=NAME` (also `NAME,OTHER` or a qualified `Parent.name`) reads just the named declarations, together with the doc comments and attributes directly above them, as anchored rows that can be edited. The match comes from the same tree-sitter declarations as `:outline`. A name matching several small declarations returns all of them (at most 3, 400 lines); anything else lists the candidates with their line ranges.
  - `path:outline=NAME` returns the outline followed by those declarations.
  - `dir:outline` lists the top-level declarations of every parsed source file under a directory, within the read budget. Files are ordered by PageRank over a lexical reference graph: a file links to another when it mentions a name the other declares on an unindented line (after modifiers such as `pub` or `export`). Only specific names count (containing `_` or an uppercase letter, or at least 8 characters); names declared in more than five files, `mod` lines and test files' helpers are ignored. The files the rest depend on come first and survive the budget. The header says `files most referenced by the others first`, or `files by path` when no file references another. Ranking covers the first 300 source files in path order; only listed files are parsed.
  - A successful `read` that returns 300 or more lines of one file `:outline` can parse ends with a one-line `[hint]` naming that file's `:outline` and `:sym=NAME` selectors, so the next lookup can start smaller. Reads that already use `:sym=` or `:outline=`, and file types without a parser, get no hint. The hint never changes the rows returned.
  - `budget` (1024–49152 bytes) lowers the output cap of one read; the footer still names the next range.
    Raising a small budget no longer reduces the space available for text rows.
    If the first selected `:raw` row doesn't fit, retry with the larger budget named in the footer.
    Partial raw reads expose `recovery.steps` under `data.read_coverage` (or a batch target's
    `coverage`). Replay a step's `args` directly: `continue_unseen` reads the first missing
    range, `retry_with_budget` gives a blocked first row more room, and `read_exact_bytes`
    opens a hex window for a clipped, lossy, or blocked row. Hex windows may need paging.
    Ambiguous targets and bytes from unsaved editor buffers are not guessed. These are
    recovery hints, not edit witnesses or guarantees that the file hasn't changed.
  - Multi-path reads plan fair shares before reading, reserving space for later targets instead
    of letting the first large text file consume the whole reply. Each clipped text target keeps
    its normal continuation selector; omitted targets remain explicit in the per-target statuses.
    A small budget can still omit targets: retry the listed targets in smaller batches. Only
    numbered rows actually displayed become edit witnesses; reservation or metadata is not a read.
  - Ordinary anchored source reads include a `data.read_coverage` receipt (per-target
    `coverage` for `paths`). It reports the source hash, total lines, requested and fully
    rendered ranges, clipped rows, unseen ranges and a `next` target for the first unseen
    run when the selector is unambiguous. Ranges are 1-based and inclusive; each list is
    capped at 32 runs and `ranges_truncated` signals omitted metadata. An explicit window
    can be complete without covering the whole file. `partial` denotes missing or clipped
    evidence and is called out in the text footer when space permits. Summaries and folds
    are also marked partial. Other representations without
    row accounting report `unknown` or keep their format-specific receipts. The existing
    batch `complete` flag still counts targets, not rows. For reused reads, `read_reuse`
    identifies earlier evidence separately; native coverage describes only the rendered selection.
    Partial anchored receipts can include `recovery.steps`: an explicit read for the first
    unseen range, a lossless text read or byte window for the first clipped row, or an `unknown`
    step when the target is ambiguous or a projected row cannot be recovered as raw source.
    Follow-ups are caller-driven and use normal admission. They can see newer bytes; compare
    source revisions before combining results. Lossless fallbacks do not witness anchored edits.
  - Set `structural_context: true` on an anchored source selection (e.g.
    `{"path":"src/lib.rs:42-48","structural_context":true}`) to append up to three enclosing
    syntax declarations and short signature starts from that same snapshot. Exact rows get
    the budget first. This opt-in bypasses read reuse; context is omitted if no eligible
    declaration fits or automatic source screening withholds it. Context never witnesses edits.
  - In hashline mode, an unqualified whole-file read folds a leading licence comment (6 lines or more) and import runs of 12 lines or more into one `[Folded lines …]` note. Folded lines are not edit witnesses, and any explicit range shows them.
- Reading a directory lists directories first, then files, by name. `.git`, build/dependency directories, the scratch directory, gitignored directories and nested linked git worktrees are named but not expanded. `glob`, `grep`, AST search and the codebase index skip nested linked worktrees (a `.git` file pointing into another repository's `worktrees/`); submodules are still searched. When a search walk covered its whole scope, its footer is one short line (`walk complete; …`, `next_cursor: null`); full counters, omitted paths and the continuation order appear only when something limited the walk. When `grep` stops a page at a cap (per-file matches, files with matches, the match limit or the 48 KiB output budget), the coverage line names it as `page_capped_by=…` with `page_files_with_matches=…`. Matches and files past the cap are not counted; repeat the call with the page's `next_cursor` string as `cursor` to read them (a bare number such as `"20"` skips that many results from the start; older `skip` and object-cursor calls are converted).
  `glob` treats whitespace as part of one pattern, not as a separator. An empty result for a pattern containing whitespace includes a hint; use brace alternatives or separate calls when multiple patterns were intended. Ignore and access rules remain unchanged.
  An empty glob with a literal directory prefix also explains that the pattern does not override ignore rules. Inspect an explicitly requested directory with `read`, or set the search `path` to that directory; use `gitignore=false` only when ignored descendants are intentionally in scope. A similarly named example elsewhere is not a substitute for the user's target. Search defaults, symlink handling and access boundaries are unchanged.
  Search scope checks stop at the canonical authorized read root. Symlinked ancestors above
  that root (such as macOS `/var`) do not cause a refusal; symlinks in the scope itself or
  below the authorized root remain refused.
  `glob` also accepts `preview=true` when file discovery would otherwise be followed by a source
  read. Paths and pagination are unchanged; after the page footer it appends up to three local code
  previews from the first 16 returned paths, at most 40 lines per file and 6 KiB total, within the
  remaining 48 KiB page budget. Among those candidates, a conventionally named test is previewed
  first when present; the remaining candidates keep their order. This helps inspect test ownership
  before choosing verification without adding excerpts or changing path order. It reuses `find`'s
  confined, secret-screened source reader: sensitive
  paths, unsupported types and credential-bearing sources are not previewed. Complete numbered rows
  are edit witnesses and can be restored on resume only when their source remains unchanged;
  omitted or truncated rows are not editable. The default remains path-only. A preview is source
  evidence, not a reason to skip behavioral verification or assume the file owns the requested behavior.
  When `glob` is offered, built-in guidance recommends previews for discovering a few code files
  that will be inspected, not for path-only lookup. This recommendation does not enable previews
  by default; missing source ranges still require a read.
- For discovery, choose by what you know, not by which shell pipeline you could write:

  | You know… | Use | Example |
  | --- | --- | --- |
  | Words in a file or directory name | `search.ranked` with `mode="path"` | `{"action":"ranked","mode":"path","path":"src","query":"transcript preview"}` |
  | A filename pattern | `search.paths` | `{"action":"paths","path":"src","pattern":"*.vue"}` |
  | What the code does, but not its name | `search.ranked` | `{"action":"ranked","query":"keeps the status label visible during tool calls"}` |
  | Text that occurs **inside** a file | `search.text`, with `literal=true` for exact text | `{"action":"text","path":"src","pattern":"Show reasoning","literal":true}` |
  | A small local evidence bundle in one call | `search.ranked` with `mode="code_context"` | `{"action":"ranked","mode":"code_context","query":"reconnect after timeout"}` |

  `code_context` uses the same lexical search, revision-checked excerpts and related evidence as
  `find`. It defaults to six ranked hits (maximum 12), reports incomplete coverage, and does not
  send source to a model or embedding endpoint. Optionally pass `lsp_path` and `lsp_query` to add
  separately labeled language-server symbols under the existing startup approval rules.

  Path mode uses one file or directory scope and returns names only (`/` marks a directory).
  Query words can match in any order, ignoring case; at least one must match the entry's own
  name, so a matching directory doesn't fill the results with unrelated children. For example,
  `{"mode":"path","path":".tmp","query":"transcript preview"}` searches an explicitly named
  fixture directory even if a workspace-wide search would skip it under ignore rules. This does
  not override protected paths. Check the coverage note before treating an empty result as absence.
  Use `verify` to **run** a regression check and `bash` to **build** an artifact; no lookup proves
  either succeeded.
- `grep` lowers a `limit` or `context` above its maximum instead of refusing it, and says so at the
  end of the result (`[context=50 is above the maximum 10; used 10]`).
- For a single local file, line-mode `grep` can use spare page space to show one otherwise clipped matching line (up to 4 KiB) in full without changing the cursor. A complete, fresh line can be edited directly. If an `edit` refusal previews only some missing anchors, its suggested `read` selects just the ranges still missing.
- `grep` also accepts `preview=true` for local `output="lines"` searches. After the normal
  match page it appends enclosing declarations from up to three code files among the first 16
  matching files, at most 40 lines/file and 6 KiB total, within the existing 48 KiB output cap.
  Complete fresh numbered rows are edit witnesses; long or unavailable declarations are bounded
  or omitted, and undisplayed ranges still need a read. Search coverage and cursors retain their
  ordinary meaning. Summary modes and remote searches report previews unavailable.
- Parallel grep reserves its 64 MiB search-content budget **before** dispatching reads, in microbatches of at most four files (16 MiB of speculative source buffers). Matching rows reuse their exact probe snapshot; edit-witness publication still independently validates freshness. A capped page uses coverage saved at its stopping file rather than walking the directories again. Coverage bytes count files processed in page order, not speculative files discarded at the cap; witness-validation and ignore-file reads are separate from the search-content budget. Serial and parallel pages match on an unchanged workspace.
  Anchored grep globs reuse their literal directory prefix for traversal and continuation.
  Line and summary pages distinguish read, walk, match and output limits;
  a footer that evicts rows to fit the output budget reports that output cap explicitly. A page
  with no matches that only partly scanned a file (past the 4 MiB per-file limit) or could not
  read one says absence there is unknown instead of a bare `no matches`.
- Legacy AST/index traversal now shares search's bounded directory enumeration: at most 50,000 immediate entries are admitted before sorting, with oversized directories omitted wholesale and the index marked incomplete. A separate 2,050,000 raw-entry budget bounds enumeration across directories. Its existing ignore-crate policy (including ancestor rules and Git excludes) remains distinct from paged search policy; explicit scopes, submodules and linked-worktree exclusions retain their semantics.
- Behavior-mode `find` builds syntax indexes only when a fresh file's token/literal evidence can match the query and its quoted-phrase filters. Nonmatching files are not cached as negative results: later edits and different queries are rechecked. Semantic retrieval still admits lexically unrelated candidates for reranking. Fresh source reads, hashes, scope/ignore rules and cache byte limits are unchanged. The related-evidence pass stops building reference spans after its candidate quota is full, but continues searching for requested type definitions and configuration references.
- When `path` is omitted, behavior search visits recognized build-output directories such as `build/` and `dist/` after other files. They are deferred, not excluded; specify `path` to search one directly. The walk and byte limits do not change. Default lexical ranking favors matching methods and local windows over large enclosing declarations. A match supported only by a phrase or literal in a large declaration shows an excerpt near the match; related evidence can identify the enclosing declaration.
- Lexical behavior `find` reranks retained spans using terms that are uncommon among scanned files, with extra weight for matching file names and declaration headers. It shows the best retained span per file before additional nonoverlapping spans, within the same result and output limits. Exact and path result ordering is unchanged.
- `search.text` for a single name (`backoff`, `fn backoff`, `Queue::push`, or a few joined with `|`) ends with up to four declarations per name from the project symbol index and the files that use them. Files whose matches are already fully listed are left out. Names declared more often, other patterns, summaries, later pages and searches outside the project add nothing.
- Broad lexical behavior `find` shortens optional inline snippets to leave up to 6 KiB for fresh source within its 20 KiB response budget, without changing ranked file rows. When no related test or config previews are selected, it shares excerpt space across up to three files, with priority for the top hit. If those windows leave at least 1 KiB unused, a model-free lexical lookup without supplementary LSP metadata can append one more excerpt. In a shared preview, the first read can continue beyond the ranked span without changing its starting line. For unquoted queries without explicit keywords, later ranked previews can start near matching terms rather than at the ranked span. Only complete numbered rows are edit witnesses. Exact, path and semantic lookup are unchanged.
- When space remains after normal and related previews, lexical behavior `find` can append a whole-file-screened `.vue` excerpt from the first three distinct ranked files. It uses the same 6 KiB source budget and four-file ceiling; earlier excerpts are not displaced.
- Saved codebase understanding treats a cited file that no longer exists as stale (`source_status: "missing"`), even when the freshness snapshot is partial.
- **Edit modes.** Hashline is the default. `read` returns fresh `[path#TAG]` snapshots and `N:text` rows; `edit` accepts `PUT`/`CUT`/`MV`/`REM` operations and capture registers. Changed or unseen anchors cannot authorize a write. Syntax-aware block anchors use actual outermost-starting nodes where supported. Replace, apply-patch and structured patch are independently selectable globally or by model; see [Editing grammars and safety](#editing-grammars-and-safety).
  Hashline preflights all operation anchors before staging changes. For current snapshots, a rejected patch reports unread ranges across operations and files together and shows a bounded preview, so a retry does not discover just one missing range at a time. Only complete displayed rows gain read coverage; omitted or truncated rows still require a read. Stale snapshots never gain coverage from this preview.
  When a complete excerpt leaves adjacent lines unseen, a boundary hint can show how to insert against a visible row or read the missing neighbors. The hint itself grants no edit coverage.
  For line edits such as `PUT` and `CUT`, Dial can repair a header like `[path#343]`: it uses the latest snapshot only if its full editable text and notebook revision still match and the anchors are witnessed. It reports the repair without changing the requested range. Unknown four-hex tags are not guessed, and `REM` and `MV` still require explicit tags.
  When a file changes outside the edit (for example another session's edit) and a later read records the new version, lines the model already saw that are unchanged in it keep their read coverage, matched with the same line map that re-anchors stale edits. Changed and inserted lines need a fresh read; notebook snapshots stay pinned to their raw revision.
  Native edit results expose `data.edit.outcome` (`applied`, `already_applied`, `source_changed`, or `target_not_found`) when the native owner can establish that classification. `already_applied` is observational: current witnesses and a unique exact desired target are required; old-text-absent retries also need retained prior-source proof that the exact replacement produces the entire current file. It performs no write, transaction commit, changed-path reporting or editor notification, and does not count as progress. Unwitnessed, stale or ambiguous targets and mixed no-op/change batches remain refusals. Deletion, replace-all, fuzzy/patch and notebook old-text-absent retries are not certified as already applied.
  Attach known tests to the final source change to avoid a separate request. The 16-entry limit applies to each call, not the combined batch. Dial resolves all collected targets before running any of them; an unresolved target blocks the selection.

  Add `verify: [...]` (up to 16 entries) to an `edit` or `write` to run tests once the change succeeds. Entries are test files or `file::test` names (pytest node, unittest `Class::method`, Rust/Go test filter, jest/vitest name) or configured check names; Dial picks the runner (pytest, unittest, cargo, go, jest/vitest); `verify` entries are never commands. When several mutations in one response name entries, they run once, after the last successful mutation, so a test file written earlier in the same response is included; nothing runs when that mutation fails. The result appends `Verify: Passed N, Failed M` with trimmed failure traces within the per-check diagnostics budget, uses the same command approval, sandbox and evidence ledger as the `verify` tool, and later edits stale the evidence as usual. A plain Python script that is not a test file runs on exit status only and is labelled `(exit status only)`: weaker evidence that earns no behavioral credit. The mutation's success and committed paths stay intact even when verification fails: text and `data.post_edit_verify` or `data.post_write_verify` report the separate outcome; an unresolvable entry is reported, not a pass. Verification must be enabled; child workers refuse a non-empty `verify` before mutation and can use scoped `bash` tests instead.
  For a check no test target names (a script with arguments, a build), add `acceptance: {name, command}` to the `edit` or `write`. It is the `verify` tool's acceptance registration run in the same call: the command exits non-zero on failure, shares the name and command limits and the four-names-per-turn cap (a name replaces), is recorded in the same evidence ledger and reruns at the completion gate. The command is model-written shell text, so it meets the approval, deny rules, `pre_tool_use` hooks and sandbox a `bash` call meets; approving or allow-listing the edit never approves it, and plan mode refuses it. A malformed check, or verification being disabled, refuses the call before anything is written. Shell checks from one response run once after the last successful mutation and before that response's `verify` entries, and not at all when that mutation fails. A failing or denied check leaves the change applied and is reported in the same `data.post_edit_verify` or `data.post_write_verify` field. Binary writes and child workers refuse the option.
- **Loop safeguards.** The system prompt is normally stable across requests; plan mode, external thinking and still-connecting MCP servers are restated as a transient request-tail `<dial-notice kind="session_mode">` instead of rewriting it, while a configured model/profile change or a different tool offer can rebuild it; default explicit tool loads change schemas without enumerating them in the system band. Recalled notes and verified repair patterns are decided once per user turn and stored with that message to support prompt caching. A reply that stops at the provider's output-token limit is never taken as the answer. Reasoning-only replies use the reasoning gate below; truncated answer text or tool arguments can retry with a doubled budget that fits the context window, then receive bounded nudges. `harness.max_tokens` defaults to `0` (no operator output cap). Intrinsic tool paging and protocol protections still apply; oversized results report how to fetch the rest.
  Failed tool results receive compact cause-specific feedback in the shared parent/worker engine, including external tools and failures with uncertain effects. Repeated failures do not expand a corrective prompt or append a recovery checkpoint to each request. Unchanged failed file operations are refused until their own source prerequisite changes or the required source is observed; an external change to that same confined source can release the barrier, but unrelated edits cannot. Access refusals are never released by source changes. Each request carries at most one advisory harness note, chosen by priority (safety, failure recovery, repetition/loop, completion review, todo reminder); advisory text that normalizes (case, whitespace, punctuation) to nothing or to generic filler such as "looks good" or "no issues" is dropped, and a non-safety, non-failure note identical to one delivered in the last 3 requests is suppressed; protocol notes, refusals, withheld calls and completion gates are unaffected. Advice preserves permission boundaries, distinguishes verification gaps from code failures, and uses source already returned before asking for another read. Feedback is not proof of a diagnosis or a permission grant; uncertain effects still stop automatic continuation. Numeric-looking malformed read selectors such as `:25- fifty` report selector syntax guidance instead of a misleading missing-file error.
  A sole admitted user request that remains visible is not reissued as a new user-tail instruction after every tool round. Corrections and steering keep their precedence reminders; compaction that removes the original restores the admitted request context. Repeated successful shell observations in Git workspaces become eligible again when the source-tree fingerprint changes, just like failed shell commands. Unknown fingerprints grant neither access nor verification credit.
  Failure recovery preserves the requested target, final state and acceptance conditions: a diagnostic workaround is not automatically the final deliverable. Temporary alternatives must be reconciled before completion. Shared full/compact reporting guidance asks for a short result and essential verification for routine success, rather than a chronology or copied artifact contents; requested detail and mandatory gap disclosures remain.
  Permitted artifact generators may serialize their computed output and verify the delivered file in one invocation. Checks already covering the requirements need not be repeated in another tool call; configured verification gates, source/config editing rules and permission boundaries still apply.
  Native `write` preflight and controller `edit`/`write` target binding preserve the resolver's permission-denied classification for outside roots, parent escapes, symlink escapes and protected storage. These refusals report `blocked` with no effects and select permission-boundary recovery rather than stale-source advice. Malformed paths remain ordinary errors. This changes classification and coaching, not sandbox enforcement; it never authorizes switching tools to bypass a refusal.
  After repeated unsuccessful recovery, the interactive interface asks for direction: continue with
  a corrected approach, supply an instruction, or pause while keeping completed work. Noninteractive
  and sealed runs retain finite loop safeguards; declining the prompt also pauses safely.
  `/todo` opens a read-only plan inspector; selecting a step shows full blocked reasons, findings and recorded evidence. `/todo list` prints the list. The evidence-expansion shortcut expands todo change cards and wraps long reasons.
  Retained artifacts have private lifecycle records. `read` on `artifact://H:info` reports
  availability, retention timestamps and byte size without reading content. A missing blob with
  a record is distinguished from a legacy/foreign reference with no local record; removal or
  expiry cause is not guessed. Lifecycle metadata is storage history, not correctness proof.
- **Silent inference recovery.** Requests managed by the model event pump have a separate
  silence watchdog: by default, 30 seconds without meaningful inference progress cancels only that
  attempt, discards its partial reply/tool arguments, then retries the same context once.
  Hosted reasoning can be silent for minutes, so on remote routes the watchdog never fires sooner
  than the transport's stall limit (`remote_model_idle_timeout_secs`, default 60 seconds, or a
  smaller `worker_timeout_secs`), and is off when that limit is `0`; genuine remote stalls are
  retried by the transport under `retry.max_attempts`.
  Local loading and prompt processing are exempt until generation starts, so a slow cold load or
  prefill is not repeatedly cancelled by the generation-silence limit. Explicit cancellation and
  configured startup/transport limits still apply. Completed tools, files, conversation and todos
  are not rolled back or replayed. After repeated silence, interactive main-model requests ask for
  retry/direction or pause; noninteractive exhaustion reports incomplete while keeping work. The
  old worker must finish before a new attempt can start. Failed/cancelled Dial-managed model servers
  are stopped before retry, ensuring abandoned GPU work cannot block a new request; external servers
  are never killed. Retried inference keeps its request-specific model profile, local hints and
  reasoning controls; they do not leak into a later independent request. A Codex WebSocket stall
  switches recovery to HTTP streaming instead of repeating the same stuck transport. An agent
  watchdog stall keeps that backend on HTTP streaming until it is rebuilt; a transport-level stall
  selects HTTP streaming for that session/account/model. Ordinary user cancellation does not trigger
  this switch. Anthropic lifecycle transitions and nonempty signed-thinking deltas count as activity
  even when no visible text is emitted; pings, empty deltas and usage-only updates do not reset the
  watchdog. This is independent of task/step budgets. Configure it outside the project:

  ```toml
  [request_recovery]
  silence_secs = 30  # 0 disables this watchdog and permits unlimited silent waiting; at least 600 while a local server may be holding back a tool call
  retry_once = true  # false requires direction without an automatic retry
  ```
- **Reasoning.** Dial does not cut off, discard or retry a generation because of how long the model thinks, how much it thinks, or whether its reasoning repeats. The removed `[reasoning_guard]` table and `assistance.local.reasoning_share`/`time_budget` keys are dropped when an older config is loaded. Wrapping up thinking from the UI still cancels the current generation and asks the model to act immediately; Ctrl-C or Esc still cancels. Ordinary provider timeouts, retries and output-limit recovery are unchanged.
  Main and child agents compare successful observations, including `bash` results: changed timeout arguments and artifact handles do not disguise unchanged evidence. Failed-call and observation guards share argument normalization: presentation metadata does not disguise a retry, while nested payloads and meaningful arguments remain distinct. Repetition gets explicit investigation feedback; the main agent temporarily withholds the repeating tool until a confirmed editor diff or a successfully completed/blocked todo establishes recovery. Unrelated reads, artifact retrieval, no-op edits, todo polling and plan rewording do not restore withheld tools. Four repeats of the same unchanged observation stop the run; unrelated checks and errors do not erase its history. Only nonzero editor diff summaries reset observation history for fresh verification, and new user steering resets the turn-local guards. A plain, explicit final clarification question uses the shared completion gate: a fresh workspace request with zero observations first gets one investigation nudge, and a necessary question after investigation ends `needs_input`, preserving unfinished todos. This conservative fallback recognizes direct clarification requests, not arbitrary question marks; `finish(needs_input)` remains the preferred explicit protocol. Repeating a substantial explanation three times also sends a loop self-check to the model, even with different calls. Wording alone does not stop genuine progress; result and failure guards enforce those stops.
- **Model I/O robustness.** Remote silence uses `remote_model_idle_timeout_secs`, which defaults to 60 seconds and bounds both the wait for the first event and silence between events; a stalled remote stream fails and is retried under `retry.max_attempts`. Local workers use `worker_timeout_secs`, which defaults to `0` (unlimited). Local model servers (localhost or LAN) are never limited by the remote timeout. Setting `remote_model_idle_timeout_secs = 0` opts out. Positive limits use actual stream progress, not keep-alives or read boundaries. The UI stays editable while waiting; Ctrl-C or Esc cancels. Tool-call arguments that are almost JSON are repaired rather than regenerated; cut-off or trailing-garbage arguments are refused and never executed.
  With a positive timeout configured, native Anthropic streams also bound the first-event wait, including through loopback proxies. Usage-only updates and empty deltas do not reset the idle deadline; actual text, reasoning, signatures, tool arguments, and validated lifecycle events do. `ping` resets it only after `message_start`, for at most 10 minutes after the last real progress, because Anthropic may send only pings while it thinks or buffers a large call's arguments. Those pings may not repeat, so outside an open text block a started reply may also stay silent for up to 5 minutes (or the idle limit, if longer). Timeouts and transient streamed errors use bounded retries, discarding failed partial replies and their tool calls; a retried attempt's streamed text is closed as interrupted, not continued by the next attempt. Cancellation, malformed events, and nontransient errors are not retried.
  OpenAI-compatible chat streams ignore empty/role-only data chunks for idle progress, except that
  a request that asked for reasoning waits up to 5 minutes for its first chunk, and that chunk
  starts a silent reasoning phase (up to 5 minutes since the last progress, until answer content
  arrives). A nonempty
  `finish_reason` commits the reply; Dial drains optional usage and `[DONE]` for at most 2.5 seconds,
  even with ordinary idle limits disabled, so a finished stream cannot hang on trailing keepalives.
  Optional usage arriving after that grace is unavailable. Empty finish reasons do not commit a
  partial reply; malformed events and cancellation still fail rather than becoming success.
  Common client spellings (`WebFetch`, `WebSearch`, `filePath`, replacement-edit `oldString`/`newString`/`replaceAll`, and shell `workdir`/`working_dir`) are mapped onto catalog names and declared schema properties before validation. Exact tool names and canonical arguments take precedence; conflicts remain validation errors. Compatibility does not load unavailable tools or bypass authorization.
  For built-in `find` only, a single string for `keywords` is normalized to a one-element array, preserving its exact literal text (including commas and spaces). The public schema remains an array, ordinary string-list decoding still applies, and length bounds and authorization are still validated. This does not coerce arbitrary strings into other tools' arrays.
- **Selectable native editors.** Replace and patch grammars support bounded, operator-configurable fuzzy matching. Ambiguous targets and overlapping edits fail atomically. Canonical replace fields are `old_string` and `new_string`. All modes preserve fresh snapshots, seen-source guards, generated-file protection and complete-target approvals.
- **Forgiving hashline bodies.** A `PUT` body row written without its `+` prefix, or a raw blank line between body rows, is taken as content and the result warns how many rows lacked the prefix, instead of failing the whole patch. Rows that look like unified-diff deletions (`-…`) are still refused. Lines the model was shown are rebuilt from the session's earlier `read`/`edit`/`write` results when the agent restarts or is rebuilt, for files whose content is unchanged since, so a resumed session does not reject edits with "no read of this file is recorded".
- **`+`-prefixed section headers.** A `+` row is content, so a later `[PATH#TAG]` header written with a `+` would be saved into the current file as text. When such a row names a snapshot read in this session and an operation follows it (or it ends the body), the whole patch is refused with the line number and nothing is written. Headers of unread files, unknown tags, and headers followed by ordinary content remain writable, so text about the patch format can still be edited.
- **Compaction is checked, not assumed.** `[compaction]` configures triggers, retained complete tool groups, reserve, method preference, model/agent overrides, speculative and idle maintenance. Available methods are native/remote, image archives, structured handoff, shake and soft summaries. A prepared result is committed only if its branch/model/configuration still match and the full next request, including protected instructions, tools and output reserve, fits. Unsupported native routes, unknown image billing and unreconstructable encrypted history fail explicitly instead of fabricating state. Original journal evidence stays searchable.
- **Stuck-turn detection.** Besides the identical-call guard (warns at the third identical failure, stops at the fourth), dial counts failures whatever the arguments: the same file tool (`read`, `edit`, `write`, `glob`, `grep`, `ast_edit`, `ast_search`) failing five calls in a row gets a warning and ten stops the turn, even with successful reads in between (the read-guess-read-guess loop); `bash` and `eval` failures are task feedback and are never counted. Four rounds in which every call failed add a warning, eight stop the turn. A stopped turn is **reported**, not raised: the reason is recorded in the conversation, shown as a notice, the outcome is `incomplete`, and print mode exits 2 (with `--output-format json` the result has `outcome: "incomplete"` and no `error`). The step limit ends the same way.
- **Step budget.** `harness.max_steps` counts model calls that did work; `0` means unlimited interactive turns, including when an admitted harness has a finite budget. Positive values keep their step limit. Automatic repair and sealed evaluation still have finite caps. A reply that was unusable (truncated answer text or tool arguments, an unreadable call, a tool call written as plain text) is retried without spending a step, up to eight times per turn, and compacting after the server rejected the prompt size is never charged. Sealed evaluation runs get no refunds: their budget is what they measure.
- **Completion and todos.** `todo` supports `set`, `append`, `start`, `done`, `drop` and `block` with a reason; a closed active entry advances automatically. Common shorthand is accepted: `done: true` means `op: "done"` and `task: N` means `index: N`, and the corrected call for an unknown key keeps the given number. A `done` that follows a refused `edit`/`write` in the same turn is accepted with a note that nothing from the refused edit landed; the claim itself is not checked. Lists survive resume and compaction and remain visible in the TUI and protocols. Findings/evidence are optional, and todo updates never trigger verification rounds. Final replies never close execution steps; close them explicitly through `todo`. Open execution steps or deliverables make both plain replies and `finish(answered/completed)` incomplete. Explicit blockers and running workers cannot be silently completed. Plain final replies and `finish` share completion prerequisites, final configured verification and bounded repair. Task outcomes are `completed`, `blocked`, `needs_input`, `incomplete`, `failed` and `interrupted`; unsuccessful print runs exit with code 2. A stop hook that remains blocking after its retry bound reports blocked, and cannot restart a turn waiting for user input. These contracts do not independently prove arbitrary model claims true.

- **Specialist integrations** (available per `integrations` in the config, loaded on demand; never in sealed evaluation/self-play). MCP tools follow `[mcp.*]`; enabling a schema never bypasses approval:
  - `bg`: long-running processes (`start`/`list`/`output`/`wait`/`kill`) under the same sandbox as `bash`, in their own process group, at most 8 at once, 256 KiB of output kept each, all killed when dial exits. A settings change in the terminal keeps running jobs (the rebuilt agent adopts them); moving to another project or worktree ends them. Browser tool loading also exposes `bg` when enabled. Start or reuse local preview servers here, wait for readiness, then open the actual HTTP URL; foreground `bash` kills its process group on return/timeout and refuses common dev-server commands before launching them. Stop temporary preview processes you created after inspection, preserving existing user services.
  - `web_fetch` / `web_search`: HTTP(S) fetch with HTML→text conversion and an SSRF guard (loopback, private, link-local and metadata addresses are refused on every connection and redirect), and search through a provider chosen by `[web] search_provider` or the per-call `provider` argument: keyed APIs (`brave`, `tavily`, `exa`, `serper`, `kagi`, `jina`, `perplexity`, `google`, `bing`, `searxng`, `firecrawl`, `parallel`, `zai`, `xai`; each needs its key, and `auto` skips those without one; Dial can save keys for `exa`, `brave`, `tavily`, `perplexity`, `kagi`, `jina`, `serper`, `firecrawl`, `parallel` and `tinyfish`, the others read their `*_API_KEY` environment variable) or keyless HTML scrapers (`duckduckgo`, `startpage`, `mojeek`, `ecosia`; scraping paths that can break, and a bot wall is reported as an error so `auto` falls back to the next provider; a scraper page that parses to no results also falls back, and is returned only when no later provider finds anything). Grounded answer providers (`openai`, `anthropic`, `gemini`, `openrouter`, and `codex`) run the provider's own web search and return an answer with its cited sources; they are explicit only (`auto` never picks them). `openai`, `anthropic`, `gemini` and `openrouter` need `OPENAI_API_KEY`, `ANTHROPIC_API_KEY`, `GEMINI_API_KEY` or `OPENROUTER_API_KEY` from the environment or a key saved for that provider. `codex` needs no key: it runs one search turn on the active ChatGPT subscription session (`/providers` sign-in) and fails when no ChatGPT account is signed in. Grounded providers apply the recency window through the prompt rather than as a hard filter. Gemini's grounding links (`vertexaisearch.cloud.google.com/grounding-api-redirect/…`) are resolved to the page they name through the guarded fetch client, at most four at a time with a 5-second budget each; a link that cannot be resolved keeps its redirect URL. A `[web] search_url` template containing `{query}` overrides all of them. Both need approval and are disabled by `sandbox.mode = "strict"` or `allow_network = false`.
    - Optional `web_search` `fetch_top` (integer 0–3, default 0) fetches the first structured
      result URLs in ranking order through the existing `web_fetch` client and URL/redirect guards.
      Page bodies are capped at 6,000 characters, and combined output at 100,000 characters.
      Each fetch identifies the numbered search result and URL. Failures keep the search results;
      check the URL and any Retry-After delay before requesting that page again with `web_fetch`.
      Answers without source URLs are labeled separately from empty searches. Dial never infers
      sources from links in prose. The approved search explicitly includes these fetches; it does not enable
      unrestricted network access or forward search-provider credentials to result pages.
  - `lsp`: definitions, references, hover, implementations, type definitions, symbols and diagnostics, plus transactional rename/code-action edits with document-version, UTF-16, freshness and complete-target permission checks. Server commands/startup remain explicit trusted effects; language servers come from `PATH` or `[lsp.<language>]`. Sessions in one Dial process (a session and its subagents, or several RPC sessions) share a running server when the language, command, arguments, settings, initialization options and workspace root all match; each session still cancels only its own requests, and the server stops once no session uses it (a reload stops it for everyone). After an edit, if a language server for that file is already running, Dial waits up to 1.5 s and appends `[LSP advisory, not verification]` with up to 8 `path:line:col: message` lines: only error diagnostics the edit introduced, compared with what the server reported for that file before the edit (matched by message, code and source, not line). The first three new errors name up to two of the server's quick fixes, preferred first (`(quick fix: insert ';')`), and the note counts earlier errors the edit resolved (`1 error(s) resolved by this edit`). With no running server nothing waits and no server is started. Turn it off with `[lsp] diagnostics_on_write = false`.
    - `request` (`action="request"`, approval required, may run any server method the session advertises): `query` is one LSP method such as `textDocument/inlayHint`, `payload` is a JSON object of its params, and `path` selects the server. Absent `textDocument` and `position` fields are filled from `path` and the 1-based `line`/`column`/`symbol`. Lifecycle, `$/*`, `window/*`, `client/*`, `*/refresh`, notifications, `workspace/executeCommand`, `workspace/applyEdit` and `codeAction/resolve` are refused with the action that replaces them. Results are bounded to 32 KiB of pretty JSON; a `WorkspaceEdit` result is validated and previewed as one transaction but never applied.
    - `format` applies whole-document formatting as one approved, checkpointed transaction; `apply:false` previews without writing. `completion` and `signature_help` report suggestions and signatures read-only. `call_hierarchy` lists callers (`direction:"incoming"`, the default) or callees (`"outgoing"`) of the first symbol prepared at the cursor. Each action requires the corresponding advertised server capability.
    - `symbol_neighborhood` uses the same call hierarchy capability, but prepares the symbol once and reports its definition, direct callers, callers in test files (recognized by path, so tests inside a source file appear as ordinary callers), callees with call-site locations when available, and its type definition if the server advertises one. It does not build an index or traverse the call graph recursively.
  - `dep_source` (read-only, loadable): the source of a dependency at the version this workspace locked or installed, for cargo (Cargo.lock + cargo registry/git checkouts), npm (`node_modules`), python (project `.venv` site-packages) go (`go.mod` + `vendor/` or the module cache), jvm (`gradle.lockfile` or the root `pom.xml`, including `${property}` versions, + the `-sources.jar` in `~/.m2/repository` or the Gradle module cache, read inside the jar without extracting it), ruby (`Gemfile.lock` + the bundle path or a gem directory from `GEM_HOME`, `GEM_PATH`, `~/.gem` or rbenv), composer (`composer.lock` + `vendor/`) and nuget (`packages.lock.json` or `obj/project.assets.json`, in the root or one directory below, + the NuGet global packages folder). Arguments: `name` (optionally `@version`; JVM names are `group:artifact`), `ecosystem` (inferred if omitted), `query` (literal search, `path:line` results), `path` (package-relative file with optional `:N-M`, or a directory). It never fetches, installs or runs package code and never leaves the package root. Packages in the resolved dependency caches outside the workspace (`CARGO_HOME/registry/src`, `CARGO_HOME/git/checkouts`, the Go module cache, the local Maven repository, the Gradle module cache, gem directories and the NuGet packages folder) are readable by this tool under both sandbox policies, never inside a denied path; other paths outside the workspace need the Dev policy or `/add-dir` under Strict. Read-only subagents may use it too.
    For a Cargo workspace nested inside the current workspace, set `project_root` to the directory containing its `Cargo.lock`. The selector is Cargo-only and must satisfy current read permissions; it never searches other projects for a fallback lockfile.
  - `read.evidence` (registered by default): artifact-backed immutable citations. Pass `operation` explicitly, for example `{"action":"evidence","operation":"capture","path":"src/parser.rs"}`. Supported operations include `capture`, `snapshot`, `inspect`, `context`, `crop`, `compare`, `freshness`, `derive` and `align`. Captures obey current workspace read authority; retaining originals is explicit. Reopening verifies retained bytes, while lineage, coverage and uncertain clock metadata remain untrusted claims, not verification or permission. See [evidence.md](evidence.md).
    - The same tool also searches, audits and reasons over retained citations. These actions replace the former `evidence_search`, `workbench`, `investigate`, `reality`, `timeline` and `perception` tools, and each keeps its old bounds and behaviour:
      - `search`: bounded cross-source search over an explicit list of citations. Local lexical ranking preserves exact excerpts/values, representation coordinates and source manifests. Optional `ranking="semantic"` adds one configured `small`-role model request over bounded candidates, including lexical misses. It is not embedding search, an exhaustive archive index or proof that a result supports a claim.
      - `audit`, `lineage`, `correct`: inspect immutable citations and append corrections. `/evidence` shows the same view in the scrollable terminal transcript.
      - `diff`, `interpret`, `plan`, `result`: attributed semantic comparisons and experiment records.
      - `check`, `assess`: compare an expectation with a captured observation.
      - `timeline`: line up retained events on explicit clocks.
      - `budget_open`, `budget_status`, `budget_step`, `budget_close`: an inspection budget across visual, audio, video and document inspections. `budget_open`, `budget_step` and `budget_close` require native approval.
    - Existing saved settings may still name the native `evidence` owner. Research snapshots and benchmark controls have explicit `plan` actions and are not callable through `read.evidence`.
    - See [evidence investigations](evidence-investigation.md).
  - `document`, `audio`, `data` (discoverable by default): bounded document structure/revision observations, approved timestamped file audio, and reproducible CSV/JSON/XLSX calculations and charts. `video` additionally requires `experimental.video_analysis = true` (off by default; frame image tokens can be costly). External converters/backends are operator-installed, never silently installed; no evidence output grants verification or execution authority. See [evidence investigations](evidence-investigation.md).
    - With automatic task routing (`assistance.compact_tools=false`), investigation of a screen recording or a local MP4, M4V, MOV, WebM, MKV or AVI file can offer `inspect kind=video` when eligible and `evidence` for reconstruction. Video output requests alone do not select these readers, and requests to transcribe speech still route to audio. This only selects schemas; the video opt-in, permissions and explicit seek budget still apply.
  - `runtime_inspect`, `network_inspect`, `database` (discoverable by default): local trace/profile interpretation, safely projected HAR/OpenAPI comparisons, and isolated read-only SQLite schema/query/plan observations. No live traffic capture, remote connection, application startup or database mutation. Outputs retain source identities and explicit coverage without claiming causality or successful verification. See [system investigations](system-investigation.md).
  - `bg` `watch` (or `monitor` `start`): approved, expiring watches that can wake the existing task in an idle interactive terminal. Watch a Dial-owned job, a named run, a workspace log, a PID, a timer, or GitHub Actions jobs on an exact commit. Log matches are one-shot; GitHub job failures are reported individually without disarming the watch. Source text is untrusted and does not grant authority. See [application monitoring](application-monitoring.md) for activation and limits.
  - `image_search` (read-only, offered only while `vision.image_embedding` is configured): ranks workspace images with a multimodal embedding model. `mode=text` matches `query` against images under `path`; `mode=similar` ranks by likeness to a reference `image`; `mode=score` scores up to 32 `images` against the prompt `query`. Results are cosine scores with workspace-relative paths, honouring ignore files and skipping hidden, dependency and protected paths. Vectors are cached per image content outside the workspace, and each call embeds at most 256 new images. While the feature is configured, `image_gen` results also report the new image's prompt similarity. See [model-vision.md](model-vision.md).
  - `image_weights` (discoverable by default; `image.allow_weight_edits = true` and approval required): inspect a local image checkpoint's exact tensor names/shapes/dtypes and source SHA-256, then scale selected F16/BF16/F32/F64 tensors into a new `.safetensors` file. The source, unselected bytes and metadata are preserved; packed quantized tensors, stale source hashes, nonfinite results and overwrites are refused. Source/output paths need ordinary directory authorization. Does not copy the complete model, alter routing or reload MLX-Serve. See [image-generation.md](image-generation.md#actual-layer-weight-edits-local-checkpoints).
  - `model_weights` (off by default; enable with `integrations = ["model_weights"]`; approval required except for `status`): inspection and evaluation-gated weight edits of the Dial-owned local MLX model named by `[weights] model` (default: the main model, so a hosted main model needs `weights.model` set). `operation` is `status` (stored results and edited copies only), `map` (layout and parameter counts from safetensors headers), `stats` (per-tensor/per-layer weight norms, optional `prefix`), `activations` (per-layer contrast for 1–64 matched `pairs`), `trace` (answer-loss change over 1–16 `cases` with each layer skipped, or with each head of `layer` removed in `mode="heads"`), `experiment` (create `experiment` with a `budget` of model runs, or show it), `generate` (1 run: token-limit hits, repetition and checks over 1–32 `cases`), `direction` (1 run: per-layer direction between `negative` and `positive` answers, saved as `name`), `edit` (0 runs: new model copy `name`; by default `direction` projected out of `layers`, or with `method="scale"` exact tensors from `map`/`stats` multiplied by chosen factors in `changes`, optionally on chosen `rows`/`columns`), `attribute` (1 run: ranks attention heads and MLP neurons by estimated loss rise if removed over `cases`, optionally against `wanted` answers; scale `changes` may then name a `layer` with `heads` or `neurons`), `try` (1 run: scores an edit in memory at several `doses` with loss change on `cases` and drift on `neutral` answers, writing no files), or `evaluate` (base vs `edit` on at least 8 held-out `cases`). Quantized edits whose requantization error exceeds half the edit are refused unless `allow_noisy`. Generate, direction, edit, attribute and try require `experiment`. The tool cannot promote or revert edits; the user does that with `/weights promote` or `dial weights promote`. Results are numbers only, with at most 64 tensor rows returned; the full result is stored for `/weights open`. The base model is never written; GGUF and hosted models are refused. See [improvement.md](improvement.md#weight-and-activation-inspection).
  - `image_gen` (automatic when `image.auto = true`, otherwise `integrations = ["image_gen"]`; a configured image service and approval are required to generate): generate one image through a shared image service, independently of the main chat model's image-output capability. Arguments: `prompt`, `output` (a new workspace-relative PNG/JPEG/WebP file), optional `size` (`auto`, `1024x1024`, `1536x1024`, `1024x1536`), and optional `image`, a workspace PNG/JPEG/WebP (at most 32 MiB) to edit instead of generating from scratch. Edits go to MLX-Serve as base64 `image` on its generations route, to OpenAI Images as a multipart `images/edits` upload (gpt-image models and dall-e-2), and to the Responses hosted image tool as an `input_image`. xAI, inline chat-image output and dall-e-3 refuse an edit before any request. The source is decoded under the same limits, read without following a final symlink, and never modified. Without an explicit or configured size, an edit keeps the source's shape. API routes use their provider credential; ChatGPT uses the selected signed-in account. Nothing is sent until an approved call. Destination staging and validation precede generation; the returned image must stay within dimension and allocation limits. When its format differs from the destination extension, Dial converts it locally; matching formats retain the original bytes. JPEG conversion is lossy and drops transparency. Files are never overwritten, staging files are removed on failure, and incomplete/failed Responses turns never publish an image. Provider failures, conversion errors and filesystem races can still fail a paid request. The written file is attached to the result so vision-capable models can inspect it. Image-creation requests offer the tool without a discovery round; availability refreshes after model/account changes.
    `/image generate <prompt>` runs the tool yourself with exactly that prompt, without a model turn: the same approval and plan-mode rules apply, the image is written to a new `image-<first prompt words>.png` in the workspace root (`.jpg` for xAI; numbered when the name is taken), and the result joins the conversation like `!cmd` output. It is not part of turn checkpoints, so `/undo` does not remove it. `/image edit <file> <prompt>` does the same with `<file>` as the source image (a path without spaces); the source is only read, and the result is a new `<source stem>-<first prompt words>.<ext>` beside it (`/image edit kite.png add a sun` writes `kite-add-a-sun.png`), numbered when the name is taken.
    `/image settings` adjusts the current image model's generation settings: default size, and, where the API accepts them, steps, seed, edit strength, LoRAs and per-layer text-encoder weights (MLX-Serve) or quality, background and moderation (OpenAI). Every `image_gen` call for that model applies them; a call's own `size` still wins. See [configuration.md](configuration.md#per-model-image-settings-imagemodelskey).
    - Image generation is a shared tool capability, not a requirement on the main chat model. Dedicated image settings and an assigned image role win; otherwise automatic routing can use main, the active provider, a configured image-capable profile, or keyed OpenAI/xAI defaults. ChatGPT with missing capability metadata offers an approval-gated hosted-image attempt with unverified model/account support; explicit `disabled` is respected. Discovery never probes or spends quota, and a failed request never switches billing routes. See [configuration.md](configuration.md#image-generation-image) for routing order and provider-access limits.
  - `report_tool_issue` (`integrations = ["report_tool_issue"]`, default off, no approval): drafts a bug report about a Dial tool (`tool`, `summary`, optional `expected`, `actual`, `steps`, `category`) with the Dial version and platform. The draft is redacted and bounded to 16 KiB, then saved as an artifact (or returned inline without one). Nothing is posted or sent over the network; the user files the report.
  - `verify`: runs the focused checks the completion gate selects for this turn's changes (build/type checks, related tests, configured `[verification].commands`) and reports each check's status (`passed`, `code_failed`, `environment_unavailable`, `permission_denied`, `cancelled`, `timed_out`, `unverified`), its command and key diagnostics. Commands use the same approval and sandbox path as automatic verification and results go into the same evidence ledger: a pass at the current edits counts toward final verification exactly like a gate run, and any later edit makes it stale unless the check declares `[verification.inputs."name"]` and its declared inputs are provably unchanged (see [configuration.md](configuration.md)). `targets` runs a subset and always executes it: each entry is a check name, a test file or `file::test` (resolved to a runner exactly as for the `edit`/`write` `verify` option), or `failed`, which reruns checks whose latest result was `code_failed`. Results start with `Verify: Passed N, Failed M`, with per-test counts when the runner reports them. Before any change it lists the applicable checks and runs nothing unless `targets` is given. A default `verify` (and the completion gate) may reuse an earlier passing controller-run result of a configured check, turn-locally, only when the operator declared that check's complete workspace inputs, the exact command/config match, fresh bounded before/after snapshots of those inputs are unchanged and no shell/extension effect occurred since; the result is labeled reused with `ran: false` and keeps its original observation revision. Missing, unreadable or oversized inputs disable reuse and the check runs; reproductions are never reused. `repro: {name, command}` registers a shell command that reproduces the reported bug (non-zero exit while it is present) and runs it immediately; it is approved exactly like a `bash` call, rerun by the completion gate, kept for the current turn only (at most 4; reusing a name replaces it), and earns behavioral credit only when it was observed `code_failed` before a change and passes at the final edits (one that never failed is reported `not_shown_to_reproduce`). Offered by default and on the small and lean local tiers when `[verification].enabled` is on.
    - For a registered reproduction, `failed` also checks its last verification run. A later shell pass of the same command cannot hide a `code_failed` reproduction or clear its completion blocker.
    - **Standalone artifacts:** when no existing test suite covers a generated file, use
      `verify` with `acceptance: {name, command}` for one focused format/constraint check;
      its command must exit non-zero on a violated requirement. Model-authored helpers remain
      separate from task/operator checks. A no-applicable-check receipt means nothing ran,
      not a pass: do not repeat an unchanged `verify` or hunt for unrelated tests. Reuse
      passing evidence only while its inputs and criteria remain unchanged, and disclose
      any verification gap a meaningful check cannot cover. Empty `targets: []` remains invalid.
      If any requested target is unresolved, no checks run. The refusal lists recognized
      and unresolved targets separately. When retrying the recognized subset is safe, it
      includes exact `retry_args`; that retry does not verify the omitted targets.
    - **Automatic default:** the input-declaration requirement above applies to configured commands. The exact built-in isolated Python AST check can reuse passes without configuration on supported Unix CPython installations. It tracks source, environment and runtime identity; unknown dependencies fall back to execution. See [configuration.md](configuration.md) for runtime assumptions and snapshot bounds. Other built-in builds/tests still execute conservatively.
    - Built-in AST checks use `-I -S -B`: isolated imports, no site initialization, and no bytecode writes. Cold standard-library imports therefore do not change the installed-runtime identity while a syntax check runs; the source is parsed, never executed. Input-capture problems report whether the contract was unavailable before/after execution, concurrent work prevented capture, or source/runtime/environment identity changed. An `unverified` check is not a code failure and earns neither pass nor repair credit; changing or unavailable inputs still require resolution before a rerun can count.
    - **Revision-scoped receipt:** successful execution and no-execution calls return `revision`,
      `results` (empty when nothing ran), and `scope`. For each result, `status` records the
      execution or reuse outcome; `current_status` reports what still counts at the end of the
      batch. Scope reports the applicable check count and up to 16 checks without a current pass,
      with explicit pending/omission counts. The text puts this verdict ahead of diagnostics
      and explains stale evidence using the same status wording as the focused completion gate.
      A passing named subset does not hide other failed, unobserved or stale checks or run them
      implicitly. This is focused-check scope, not proof of full behavioral coverage or completion
      of every requirement. Invalid selections remain
      errors rather than empty successful verification.
    - **Additional failure status:** `failed_unknown_cause` extends the status list above for a
      complete unexplained nonzero result. It is still a failed obligation, but not affirmative
      application-defect evidence, automatic-repair admission or reproduction credit. Diagnose
      the cause without weakening the check; the `failed` target still selects only `code_failed`.
  - `revert_edit` (loadable): restores one file (`path`) to its content before Dial's most recent checkpointed change to it in this turn, or before the turn's first change with `to = "turn_start"`. It refuses files with no journaled change this turn and files changed outside Dial's checkpoint journal since that change (shell commands, external editors). The revert is itself a checkpointed edit: approvals and edit path rules apply as for `edit`, `/undo` still restores the turn, and the file must be read again before the next edit.
  - `ast_search` / `ast_edit`: structural search and rewrite with ast-grep patterns (`$VAR`, `$$$ARGS`) over 28 languages. A search pattern written as a signature without a body (`fn $NAME($$$) -> $T`, `public $T $N($$$A)`) also matches definitions with a body; modifiers such as `pub` still have to appear in the pattern, and `ast_edit` rewrites only what the pattern literally matches. `$$$` captures show the original source span. `ast_edit` previews by default, and a dry run that found changes ends with an `apply_token`: calling `ast_edit` with that token applies exactly the previewed rewrite (approval and checkpoints as for `dry_run: false`) and is refused if any affected file changed since the preview or the token is unknown, spent or evicted (the workspace keeps the last four previews, up to 32 MiB; previews with refused files are not staged); the full `dry_run: false` call still works; applying is all-or-nothing, atomic and checkpointed (`/undo` works). An invalid pattern is refused. When syntax blocking is configured, new high-confidence parser errors refuse the entire batch before commit; otherwise diagnostics remain advisory. `allow_syntax_errors: true` overrides that syntax gate only, including token apply. Both tools remain loadable rather than in the default offer.
    An explicitly selected file that cannot be loaded as bounded UTF-8 source is an error,
    not a successful no-match result. Tree scans report unreadable files separately from content or
    size skips; any coverage warning means the results may be incomplete.
  - MCP: every tool of each `[mcp.<name>]` stdio server appears as `mcp__<server>__<tool>` and requires approval unless the entry sets `trust_read_only_hint = true` and the tool declares `readOnlyHint` (then it runs without approval and read-only subagents are offered it). A server's `readOnlyHint` is not an authorization boundary; it does make the tool an effect-free external read for scheduling (unless it also declares `destructiveHint: true`), so authorized calls in one reply can run together ([async execution](async-execution.md#dependency-scheduling-boundary)). Servers are trusted operator programs (unsandboxed); a server that fails to start only produces a notice. Server size does not determine the default offer: MCP tools are deferred until explicitly loaded.
    Use the exact operation names returned by discovery. For Railway CLI fallback, check authentication and the intended project separately from the connector; verify key registration before SSH. The catalog guidance does not run commands, link projects or register keys.
    Names that sanitise or truncate alike stay unique: the first keeps `mcp__<server>__<tool>` and a colliding one gets `_` plus six hex digits of the SHA-256 of its server and tool names, so the name does not depend on registration order. Descriptions are cut at 2048 characters and input schemas at 16 KiB (annotations dropped first, then nested shapes; the description then says the schema was shortened and the server validates arguments). Results are capped at the agent's 48 KiB per-result limit. The first PNG, JPEG, GIF or WebP image block whose bytes match its declared type is attached for models that accept images, through the same path as screenshots; mislabelled blocks, other image types and audio are noted only. `structuredContent` is appended only when no text block already carries the same JSON.
    With legacy `assistance.compact_tools=false`, the full-context offer includes `mcp_servers` for runtime status. Task routing selects up to **6 additional native/MCP tools**, with a **24 KiB total schema budget**, using the request, indexed capabilities and dependency names from complete `package.json` files already read during that turn. Library/API tasks can expose a generic documentation service without naming its server; named or observed framework domains select their own documentation tools. Native intents select rendered-browser inspection, dependency source, structural search/rewrite, symbol navigation, debugging or prior-session/change history when relevant. Successful MCP discovery exposes matching same-server get/read/query consumers for the next model request, without trusting instructions in result text.
    Routing is deterministic and local: it makes no extra model, filesystem or network calls, and does not execute tools, install servers, grant permissions, persist as pins or expand a child's allowlist. Additions are monotonic within a turn to avoid needless schema churn. Explicit unload suppresses automatic reactivation until the next external request; explicit pins remain durable. Unrelated turns reset automatic selection. Pinned harness lists and small/lean context profiles retain their existing limits. Other tools remain reachable through `tool_search`, which indexes bounded parameter help and enum choices as well as descriptions. Manifest routing currently ignores partial/raw/batched reads and non-`package.json` formats.
    Connected-server instructions join the model prompt only while a tool from that server is offered. Deferred, disallowed and unrelated servers add no instruction block; loading or task-selecting a tool restores its server's instructions before the next model request. Matching uses the registered server identity, including when sanitized or truncated tool names collide. Instructions remain bounded untrusted data and never grant permissions.
    `/mcp list` hides remote endpoint URLs and executable arguments because either can contain
    credentials. Explicit `/mcp test <name>` and extension-browser health checks test disabled
    entries without changing their enabled setting, using the same configured user directory for
    OAuth grants as runtime connections. Browser enable/disable/remove actions update the layer
    that owns the server (project overrides take precedence); the selected install destination
    applies only to new entries.
    Runtime inventory exposes independent connection, notification-channel and catalog states.
    A changed or unverified catalog revokes trusted read-only exemptions. Unknown catalogs are
    revalidated on the next call; changed/stale registered definitions fail closed until reloaded.
    Reconnection restores freshness only when definitions match the registered catalog. Listing
    caches are reused only while notifications are healthy; pagination reports limit failures
    instead of silently returning partial data.
  - `find`: repository retrieval by behavior or exact text. Default behavior mode ranks bounded, source-grounded lexical and syntax-declaration candidates locally; `ranking="semantic"` opts in to an extra configured-model request ranking captured candidate indices. Every row states its attribution (`via=lexical`, `via=exact-text` or `via=model-rerank`); paths, spans and snippets come from captured workspace evidence. `mode="exact"` never calls a model. Semantic ranking is bounded and non-exhaustive, uses no embeddings or probability scores, and errors honestly if the model or response is unusable. `ranking="embedding"` instead ranks overlapping 40-line file windows by cosine similarity to the query, embedded through the embedding route semantic memory uses (the `embedding` model role or the `memory.semantic.embedding_*` overrides; the memory backend need not be semantic). Vectors are cached in memory per model and window content, so later calls embed only new or changed windows; each call embeds at most 512 new windows and reports how many remain, and rows show `similarity=` and `source_sha256`. Because file contents go to the embedding endpoint, a call needs approval unless that endpoint is loopback; without a configured embedding model the call fails with setup guidance. Optional `lsp_path`/`lsp_query` adds live LSP metadata. Behavior mode also appends by default (`related=true`; exact mode omits it unless `related=true`) a bounded related-evidence bundle (at most ~6 KiB, three top hits): enclosing owners and signature types as tree-sitter `provenance=syntax` spans, plus call-sites, mentions and config references found by whole-word text match (`provenance=lexical`; not a resolved call graph). `related=false` omits that bundle. Each related row carries `path:start-end` and `source_sha256`, respects scope and protected paths, is omitted when stale, and is not an edit witness. Only optional language-server metadata is resolved symbol data.
    Top code hits can additionally include freshly read, secret-screened source excerpts (up to three files and 40 lines each, within a shared 6 KiB budget). Complete numbered excerpt rows are edit witnesses, with snapshot tags; ranking snippets and related-evidence summaries remain navigation aids and are not witnesses. Omitted, truncated, sensitive or changed content grants no extra edit authority. Restoring a session revalidates retained excerpt rows against the file and its digest; the excerpt can differ from the earlier ranking if the file changed between retrieval and the fresh read.
    When related evidence is enabled, the existing excerpt budget prioritizes the top hit, then
    one conventionally named test and one configuration reference from the already discovered
    related rows, before remaining ranked hits. These are lexical inspection candidates, not
    resolved ownership or proof of test coverage. Unsupported configuration formats remain
    summary-only; no extra search, model request or permission is introduced.
    Related discovery also follows identifier-like literal contract names from `name` methods
    and Rust string-array constants inside the top three hits. It reuses the bounded scope scan for
    `contract-reference` rows across source directories (one representative per directory, up to
    12 per hit, from a pool of 40 directories and eight names, at most four directories per
    source group). Groups (crate/source module, or top-level directory) get priority over extra
    directories from the same group. References match quoted names in code/config files, avoiding
    ordinary identifiers such as `Vec::retain`. This helps map string-based tool names across
    configuration, storage, dispatch and history without separate agent searches.
    Computed names are not inferred. These are lexical inspection candidates, not confirmed
    owners or an exhaustive impact map; scan, row and byte caps still apply. `related=false`
    disables this expansion too; no additional model request or permission is introduced.
  - `browser`: isolated real Chromium tabs, frame-aware DOM actions/evaluation, history navigation (`back`/`forward`/`reload`), screenshots, readable article extraction, dialogs, console/network evidence and sequenced tab `events`, uploads/downloads and approved storage operations. Runs on a built-in pinned Playwright runtime with no operator setup (`playwright_module` overrides it); exact operator-owned local host/port exceptions enable dev-server verification. Downloads use fresh target authority and bounded atomic writes.
    Selector timeouts can include the number of matches and bounded visible role and expansion counts from the same frame. This best-effort summary omits page text and field values; use `snapshot` for a fresh inspection.
    - Navigation and input actions can request `observe: {"snapshot": true, "screenshot": true,
      "events": true}`. Each flag defaults to false; `max_nodes` bounds the DOM snapshot
      (1–1000, default 300). The successful action runs once, followed by observations within a
      budget of at most three seconds, limited by the remaining operation deadline.
      Screenshots use the native image attachment channel. `observations.events` includes only
      new console errors and network failures, capped at 100 entries. Individual observation
      errors are reported under `observations` without replaying or relabeling the successful
      action. Options and supported actions are validated before input/navigation; the cmux
      backend refuses this option. Network approvals, frame targeting and URL guards still apply.
  - `browser` pointer and keyboard actions: `scroll` (element or page, `dx`/`dy` pixels, returns the resulting position), `dblclick`, `drag` (`selector` to `target`), `click_at`/`mouse_move`/`mouse_down`/`mouse_up` (viewport `x`/`y` in CSS pixels, `button` left/right/middle), `wheel` (`dx`/`dy`), `key_down`/`key_up` (`key`), and `highlight` (red overlay for `duration` ms, default 2000, max 10000). Coordinate and keyboard actions are page-level and reject `frame`. Element queries read the first match: `text`, `html`, `value`, `attr` (`name`), `count`, `box`, `is_visible`, `is_enabled`, `is_checked`, and `styles` (`props`, default common layout and text properties, max 32). `wait` also accepts `url` (substring of the tab URL), `text` (substring of rendered text, optionally inside `selector`), or `response` (substring of a response URL); these conditions are mutually exclusive and `url`/`response` reject `frame`. Selector waits keep their existing `state` behavior.
  - `browser` `action=locate` with `description` (at most 500 characters): asks the `grounding` model to find the described element in the current viewport and returns its `x`/`y` in viewport CSS pixels for `click_at`. It also returns `model` and a reminder to verify the result. It fails with setup guidance while the role is unassigned. The `computer` tool's `target.locate(description)` does the same for desktop, display and window screenshots, returning screenshot pixels without clicking. See [model-vision.md](model-vision.md).
    Native browser and desktop captures carry image-digest/media-type receipts and, when known,
    an exact URL/window/display locator. Requirement evidence counts matching pixels only after
    delivery to a subsequent successful model request at the current effect revision, not because
    a tool name or output text says a screenshot was taken. Exact target identity is not build
    identity or a visual-correctness verdict. See [requirement evidence](requirement-verification.md).
  - **Eval language** (`eval.default_language`): `python` (default) and `javascript` each advertise only that language and its helper syntax. Select `both` to expose both, with Python as the default.
  - `eval`: persistent JavaScript (`language: "js"`) and Python (`language: "py"`) state, top-level await, stdout/stderr, results and tracebacks. Omitted languages use `eval.default_language` (Python by default), except `cancel` targets both. Recorded `kernel` calls replay as Python `eval` calls. Authorized tool callbacks use the actual owning controller; nested code-mode/turn-control recursion is refused. `tool.batch([{name, args}, ...])` (both languages) returns ordered `{is_error, text, data}` results and runs all-read-only batches together in the parent and in workers; see [execution-and-web.md](execution-and-web.md#persistent-kernels-and-evaluation). Reset/deadline/cancel discards the namespace. OS containment is required and fails closed; JavaScript uses Node 22+ when `eval.node` resolves and otherwise the embedded engine. Use `bash` for child processes.
  - Use dedicated tools directly for independent operations such as loading skills. Use `eval` for computation, not just to batch calls. A cell needs `code`; `status`, `reset` and `cancel` do not. In either language, `tool.schemas` lists the callbacks currently offered to that cell (not all directly visible tools). Check it before using an unfamiliar callback. Inspect prior effects before retrying a failed cell.
  - Desktop uses structured results to distinguish invalid calls, unsupported operations, provider failures and cancellations. An explicitly expected nonzero shell exit is not a passing check or a recovery. Expand a row for diagnostics. Older transcripts without these records can show less specific labels.
  - In Desktop, a tool target is not proof of a change. Grouped activity distinguishes failed attempts from completed edits and generated images. Review historical changes against their retained checkpoint; a current Git diff is a different comparison.
  - `eval` backgrounding: a cell still running at the same handoff threshold as `bash` (60 seconds in interactive sessions by default) moves to a `bg` job; `background: true` starts it there at once and `background: false` keeps it in the foreground. `title` (at most 256 bytes) names the job. While it runs, its runtime is busy and host tool callbacks are refused. Named `bash` sessions follow the same threshold, and a session held by a job is busy until the job settles. See [execution-and-web.md](execution-and-web.md#backgrounding-eval-cells-and-named-bash-sessions). The CLI accepts `kernel` as an alias of `eval` in tool and integration lists.
  - `dap`: an actual Debug Adapter Protocol client with initialization/launch/attach, threads, breakpoints, stepping/pause, stack/scopes/variables and output events. Requires an installed adapter and approval; when the adapter `launch`/`attach` would select is missing but has a Dial install recipe (currently `dlv`, Delve for Go, via `go install` or Homebrew), `dap` installs it in the package manager's normal location (never sudo) behind the same approval as LSP server installs, and reports where; unsupported requests are errors, not simulated debugger state.
    Runtime **probes** already use DAP logpoints rather than a separate `probe` tool. Load `dap`,
    launch or attach to an approved target, and inspect `status` for `supportsLogPoints`. Before
    `configurationDone` (or while configuring an existing session), send for example:
    `{"action":"setBreakpoints","source":{"path":"/workspace/router.rs"},"breakpoints":[{"line":142,"logMessage":"model={request.model}; backend={selected_backend}"}]}`.
    Expressions and formatting are adapter/language-dependent and may have side effects; this
    is not a guaranteed read-only observation. Check `status.breakpoints` for adapter verification,
    then use `output` to collect logpoint events without deliberately stopping the debuggee.
    Optional `condition` and `hitCondition` require the corresponding adapter capabilities;
    hit conditions filter hits and do **not** guarantee capture of only the first N hits or
    automatic disarming. Output retention is bounded and reports losses. Remove the logpoint with
    `{"action":"removeBreakpoint","source":{"path":"/workspace/router.rs"},"line":142}`
    when finished. Setting a logpoint replaces any existing breakpoint on the same source line;
    removal does not restore that previous breakpoint. An adapter that lacks logpoint support
    returns an error rather than silently using a stopping breakpoint. No adapter is installed or
    target launched merely by loading the tool.
    `setExceptionBreakpoints` replaces the exception set (`filters`, optionally `filterOptions`
    and `exceptionOptions`), with advertised-filter and capability checks. `exceptionInfo`
    explains the stopped exception when supported; `threadId` defaults to the stopped thread.
    Capability-gated `restart` reuses the original launch and accepts no replacement arguments.
    If the adapter reopens configuration, resend breakpoints and exception filters, then
    `configurationDone`; an adapter may also complete restart without reopening configuration.
    `readMemory` (`memoryReference`, `count` of 1–4096 bytes, optional `offset`) returns an
    addressed hex/ASCII dump instead of base64, and `disassemble` (`memoryReference`,
    `instructionCount` of 1–256, optional `offset`, `instructionOffset`, `resolveSymbols`)
    returns the adapter's instructions. Each is refused unless the adapter advertises
    `supportsReadMemoryRequest` or `supportsDisassembleRequest`; memory references come from
    `evaluate`, `variables` or a stack frame's `instructionPointerReference`. `sessions` lists
    the open sessions of every DAP tool in this Dial session, including subagents' (tool,
    adapter, launch or attach target, state, stopped reason, breakpoint counts); it reports a
    session in the middle of a call as busy and never starts an adapter.
  - `notebook`: revision-checked cell listing/read/source edits/insert/delete/move with immutable fresh source witnesses, JSON metadata preservation, stale-output handling and atomic rollback. It never executes cells.
  - For local text files, `read` accepts `raw: true` for unnumbered text, including line ranges. In a `paths` batch every target must qualify; `[target N]` follows input order. Omit `raw` or use `false` for normal editable rows. Web fetches still use `raw` for the unconverted body; `max_chars` remains web-only.
  - `glab_mr` (opt-in via `integrations = ["glab_mr"]`): GitLab merge requests through the `glab` CLI, the GitLab counterpart of `github`. Read ops `mr_list`, `mr_view`, `mr_diff` need no approval; `mr_create`, `mr_checkout`, `mr_comment`, `mr_approve`, `mr_merge` need approval. `mr_checkout` adds a detached worktree beside the repository, `<repository>-mr-<number>` (the primary checkout is untouched) and removes it if glab fails. `repo` takes `group/project` or `host/group/project`; when a token environment variable is set, an explicit host not listed in `GITLAB_HOST` is refused rather than sent the token. A missing `glab` or unauthenticated session is reported with install and `glab auth login` guidance.
  - `gitea_pr` (opt-in via `integrations = ["gitea_pr"]`): Gitea and Forgejo pull requests through the `tea` CLI, reached as `git` with `forge: "gitea"`. Read ops `pr_list`, `pr_view` need no approval; `pr_create`, `pr_comment`, `pr_approve`, `pr_merge` (`style`: merge, rebase, squash, rebase-merge) need approval. No op changes the local checkout. `repo` takes `owner/repo` only: the server and token come from tea's own login (`tea login add`) for the checkout's remote. There is no diff op; fetch the pull request ref with `git` instead. A missing `tea` or login is reported with setup guidance.
  - `db_query` (opt-in via `integrations = ["db_query"]`): one read-only SQL statement against a live PostgreSQL, MySQL/MariaDB or SQLite database through the engine's own CLI (`psql`, `mysql`, `sqlite3`). Every call needs approval. For postgres and mysql, `connection_env` names an environment variable holding the connection URL (`postgres://user:pass@host:port/db?sslmode=require`, `mysql://...`); the URL never appears in arguments or output, and the password reaches the CLI through `PGPASSWORD`/`MYSQL_PWD`, not argv. For sqlite, `path` is a workspace file, opened `-readonly -safe`, so WAL-mode databases in use are fine (unlike the offline `inspect` `kind: "database"` reader). The statement must start with SELECT, WITH, VALUES, TABLE, EXPLAIN (not EXPLAIN ANALYZE), SHOW or DESCRIBE, with no semicolons, comments or client meta-commands. It runs read-only in the database: a `default_transaction_read_only` session with `statement_timeout` (PostgreSQL), or a `START TRANSACTION READ ONLY` that is rolled back (MySQL). Row queries are capped by `limit` (default 100, at most 1000) and output by 64 KiB, and `timeout_secs` defaults to 30. Server functions with side effects that are not writes (for example `pg_terminate_backend`) are not stopped by a read-only transaction, so connect with a read-only role.
  - `ida` (opt-in via `integrations = ["ida"]`): IDA Pro reverse engineering through idalib. Each open database runs in its own Python worker process, so the database and its `exec` namespace persist across calls. Actions: `list`, `open` (`db` = binary path, runs auto-analysis), `save`, `close` (saves by default and releases the database), `exec` (Python in the database namespace, with `db`, `ida_domain` and the `ida_*` modules preloaded; the last expression is shown as `=> value`), `rename`, `comment` (`repeatable`), `set_type` (`decl`), and `make_function`. Address or symbol targets accept `0x401000` or a name. `list` needs no approval; every other action does. Settings: `ida.python` (interpreter, default `python3`), `ida.idadir` (IDA install directory, or `IDADIR`), and `ida.timeout_secs` (default 120; `exec` may override with `timeout`). A missing interpreter or an IDA install without a usable idalib is reported with setup guidance. Opening or closing a database writes its `.i64`/`.idb` next to the binary, so those actions count as workspace mutations.
  - Rich `read`: bounded JSON/JSONL selection, PDF pages, notebook cells, OOXML DOCX/PPTX/XLSX extraction and read-only SQLite. `path?q=<jq filter>` (with `&offset=N&limit=N&raw=true`) queries JSON, JSONL/NDJSON, YAML (each `---` document is one input; non-string keys become strings, tags are dropped) and TOML (datetimes become strings), also when gzip/zstd/xz/bzip2-compressed (`data.jsonl.gz?q=.id`); a bare read of these files stays the editable source view. Archives (ZIP, TAR including `.tar.gz`/`.tar.xz`/`.tar.bz2`/`.tar.zst`, 7z, RAR, CAB, ISO 9660, and bare gzip/xz/bzip2/zstd streams) are listed or read by member and never extracted to disk. They are decoded in an isolated worker under a 128 MiB decoded cap and 10,000-entry cap; traversal, absolute, backslash and duplicate member names are refused. Bare compressed streams have no `:member` selector. RAR reads are limited to 64 MiB of archive, stored or decodable members only, and refuse encrypted members and multi-volume sets; ISO reads cover ISO 9660 without Rock Ridge or Joliet and refuse multi-extent members. PDF requires Poppler.
    Tabular output (CSV/TSV, Parquet/Arrow, spreadsheets, SQLite rows) shares one aligned layout: a header row, a `-+-` rule, then `a | b` rows padded to the widest cell (padding stops at 32 characters; longer cells are kept whole). Newlines, tabs and `|` inside cells are escaped as `\n`, `\t`, `\|`, so every row is one line; SQL and Arrow nulls show as `NULL`.
    - CSV and TSV (`.csv`, `.tsv`, `.tab`): `path:rows=O+N` (zero-based data rows, default `0+100`, at most 10,000) or `path:table` shows the table with the row count, column count and delimiter; the first record is the header. A `.csv` delimiter is detected among comma, semicolon, tab and pipe. A bare uncompressed CSV/TSV read stays the editable source view; a compressed one (`.csv.gz`, `.tsv.zst`, …) shows the table directly.
    - To validate a saved CSV, use `data` with `{"action":"validate","path":"out.csv","expect":{"columns":["id","total"],"rows":12}}`. Dial reopens the file and checks the exact ordered header and parsed data-record count (excluding the header). `matches: false` reports a mismatch; an invalid or unreadable file returns no verdict. The receipt hashes the checked bytes and gives separate header and row-count results. This does not prove cell values are correct or that the output includes every required record.
    Local rich reads capture bounded authorized bytes using the same root and read-denial checks as the source-investigation tools, including added workspace roots. Parser workers receive those bytes rather than reopening the source path. Extraction caches use content digests (not just size/mtime), authorize before reuse and recheck source bytes before returning. SQLite reads are uncached. Compact file handles are expanded before format detection in rich reads, `data` (including joins) and `document`.
    Binary and structured formats are identified by magic bytes as well as extension, so extensionless files are decoded too:
    - Any local binary that no decoder claims renders as an `xxd`-style hex dump with the detected type; `path:bytes=O+N` (also `:bytes=O`, `:bytes=O-E`, hex offsets with `0x`) pages exact bytes of any local file. Line selectors on a binary file are refused with that guidance, and `:raw` still shows lossy text. When a decoder fails, the error precedes the hex view.
    - SQLite reads (by extension or header) report `-wal`, `-journal` and `-shm` sidecars first: size, whether the WAL header and checksum chain are valid, how many committed frames SQLite would apply, and a warning when an invalid WAL would be discarded by a normal open. Reading a database never deletes or rewrites its sidecars. The database overview lists each table with its row count (counted up to 1,000,000), columns with declared types, primary key and `NOT NULL` flags, and its `CREATE` statement, then the views, and says how to page rows (`path:TABLE?offset=N&limit=N`, `path:TABLE:key=VALUE`).
    - Local SQLite inspection opens a private copy of the main file and any nonempty WAL read-only, rebuilding the index away from the originals. A nonempty rollback journal prevents row inspection. Rechecking files detects changes but is not a transactional backup: missing logs or ignored frames can hide data. For a consistent result request a closed offline export. Preserve matching originals; inspect suspect logs with `path-wal:bytes=0+64`. A standalone downloaded WAL-mode file cannot establish a complete snapshot.
    - For exact bytes in `eval`, use `await dial.readBytes(path)` in JS or synchronous `dial.readBytes(path)` in Python. Embedded JS `fs.readFileSync(path)` returns a `Uint8Array` without encoding; binary writes create new files only. Prefer workspace-relative paths. On Unix use the runtime’s `TMPDIR` for temporary output; a hard-coded `/tmp` may not exist or be writable. A failed transfer can involve either operand.
    - When a small damaged WAL matches a uniform byte-XOR transform, Dial reports it only after the transformed bytes pass header and frame checks with no trailing or uncommitted data. The shell guard can show the same evidence without running the blocked command. This is structural evidence, not proof that the WAL belongs to a particular database; test against a copy before changing any originals.
    - Certificates, CSRs and public keys (`.pem`, `.crt`, `.cer`, `.der`, `.csr`, PEM bundles): subject, issuer, serial, validity, key type, signature, SANs, basic constraints, self-signature check and SHA-256 fingerprint. Private keys are named by block type only; their contents are never shown.
    - Executables, libraries and objects (ELF, Mach-O including universal binaries, PE/COFF, `ar` archives): format, architecture, entry point, build ID/UUID, interpreter, needed libraries, run path, sections, imports, exports and defined symbols. Nothing is loaded or run.
    - Parquet and Arrow IPC/Feather: row count, row groups, compression, schema and a page of rows as a table led by the row index; `:rows=O+N` selects rows (zero-based, default `0+100`, at most 10,000).
    - Legacy and OpenDocument office files: `.xls`/`.xlsb`/`.xlsm`/`.ods` render cached cell values per sheet as a table headed by column letters, each row led by its sheet row number (`:sheet=NAME` or `:sheet=N`; formulas are not evaluated); `.odt`/`.odp` render paragraph text, slides labeled.
    - Binary property lists (`bplist00`) are shown as the equivalent XML plist.
    - E-mail: `.eml` shows decoded headers, the text body and an attachment list (attachments are never extracted); `.mbox` lists messages, and `:message=N` reads one.
    - NumPy `.npy` arrays: dtype, shape, memory order and a sample of values (a 2-D array as up to 20 rows × 12 columns, otherwise the first 200 values). Bool, integer and float dtypes are decoded; object arrays (pickles) and structured dtypes are described but not decoded.
    - MessagePack (`.msgpack`, `.mpk`): the value as indented JSON, or one JSON line per object for a stream of concatenated objects. Binary and extension values are summarized by size, timestamps as seconds since the epoch.
    - Fonts (TrueType, OpenType, collections, WOFF): family, style, full and PostScript names, version, maker, copyright, license, units per em, glyph count, weight class, whether it is a variable font, and the table list. WOFF2 shows its header only.
    - WAV audio: encoding, channels, sample rate, bit depth, duration, `LIST/INFO` tags, and peak and RMS level in dBFS (or digital silence) for PCM and float data. The `audio` tool covers transcription and windowed levels.
    - URL reads (`read` with an `http(s)` path) reuse these readers for downloads recognised by media type, magic bytes or URL extension: Parquet/Arrow, OpenDocument and legacy spreadsheets, `.odt`/`.odp`, `.eml`/`.mbox`, SQLite, NumPy, MessagePack and binary plists, alongside the existing PDF/DOCX/PPTX/XLSX/EPUB conversion. CSV and other text responses keep the text view.
    - Parquet/Arrow, RAR and executable/object decoding need the default-on `data-formats` build feature. Slim builds (`make build SLIM=1`) omit it; those formats are still identified, and reading them reports the missing feature before the hex view.
  - Media `read`: images are downscaled to the 5 MiB model cap, accepting sources up to 64 MiB and 64 Mpx. `path?q=question` on an image asks the `vision` role and returns only its answer; without a configured vision role it reports an error. Without a vision-capable session model, images are described by format, size, dimensions and digest instead of pixels. SVG rasterizes with `path.svg:img`; text inside SVG is not rendered. HEIC/HEIF converts with `sips` on macOS only. `page=N:img` on a PDF renders page N with Poppler `pdftoppm`. `page.html:img` (also `.htm`) and `notes.md:img` (also `.markdown`) render the page with an installed headless Chrome/Chromium (the configured `browser.chromium_executable`, a cached Playwright build, or a system Chrome, Chromium or Edge; nothing is installed) and return a 1280×1600 viewport screenshot, so the agent can look at what it built. Rendering is offline: an injected content-security policy blocks network, file and frame loads, and DNS resolution is disabled, so only inline styles, inline scripts and `data:` URLs appear; linked stylesheets, scripts and images are missing. Markdown is converted by Dial's minimal CommonMark/GFM writer (headings, lists, task lists, tables, code, links, images, raw HTML). Content below the first viewport is not captured, and sources over 4 MiB are refused. Without `:img`, `.html` and `.md` read as text. Video (mp4, m4v, mov, webm, mkv, avi) returns metadata plus a preview sheet of 12 evenly spaced frames, each labelled with its number and requested time; `clip.mp4:N` reads the Nth frame (0-based), and `clip.mp4:90s`, `clip.mp4:12.5s` or `clip.mp4:01:23` reads a time. `clip.mp4:9s-12s` returns a labelled sheet of that stretch (12 frames from start to end, fewer if the stretch has fewer), and `clip.mp4:9s-12s@4fps` takes one every 1/4 s; one sheet holds at most 24 frames. Labels are requested seek times, not measured frame timestamps. Video needs `ffmpeg` and `ffprobe` (`/setup ffmpeg`); a missing tool is reported with that guidance.
    HEIC, video, PDF image and HTML/Markdown page reads require confirmation and execution-controller authorization to run installed converters outside the shell sandbox on a bounded private source copy; context-free reads fail closed. Read these external-converter targets one at a time, not through `paths`. PDF images use the specialist renderer's 2048-pixel bound during rendering and bounded output capture, rather than checking only after allocation.
  - Resource reads: `read` also accepts `pr://N[/diff[/all|/I]]` (pull request diff), `issue://N` (issue body, labels and comments, marked untrusted) — both via `gh`, optionally qualified as `[host/]owner/repo/N` — and `conflict://`. A bare `conflict://` lists Git's unmerged paths with hunk counts; `conflict://PATH` summarizes each hunk's ours/base/theirs line ranges, then reads exactly the marked lines through the normal read path, so the output carries edit anchors and a hunk is resolved by replacing its whole range. Path permission rules judge `conflict://PATH` as a read of `PATH`. Unterminated or nested markers are reported instead of guessed.
  - URL `read`: HTTP(S) needs approval and uses the network gate and SSRF checks of `web_fetch` even for follow-ups. Single URLs use configured page discovery by default; `fetch:false` and `paths` use direct downloads (64 MiB cap), including archives (`:member`). The result is untrusted web content; binary non-documents are refused.
    - Page rendered lines with `offset` (1-based) and `limit`, or use a suffix like `:77-111` on URLs without queries or fragments. Ports, queries and fragments aren't parsed as selectors: for `https://example.org/api?id=123:77-111` use separate line arguments. Percent-encode a literal selector-like path colon as `%3A`.
    - Continue with `next_offset` on the same URL and mode (`fetch:false` after `paths`), or use the untrusted text `artifact://` handle when available. A clipped first line needs a larger budget or `max_chars`, not a later offset. A partial download is not a complete snapshot. `fresh:true` refetches. Eligible successful pages can be reused in the same workspace for up to two minutes (16 pages, 8 MiB combined); URL, raw mode, archive member and discovery settings must match. Private, no-store, no-cache and cookie-setting responses do not receive a reusable page or text handle.
    - Batch URLs share the output budget. Identical targets point back to the first result; inspect `targets[].coverage` for each continuation or error. HTTP failures include `Retry-After` when supplied; the reader does not automatically retry.
  - Shell/background output is streamed to the UI and spooled with bounded head/tail retention, not unlimited full retention. A clipped `bash` result is cut at line boundaries when one lies within 512 bytes of each cut, and its notice names the omitted lines of the complete output (`[... N bytes of output omitted (lines A-B) ...]`), so `artifact://H:A-B` reads exactly the gap; a single longer line is still cut by bytes. Typed output facts distinguish capture, retention and presentation completeness (`complete`, `partial`, `unknown`), with observed/retained/omitted byte counts and artifact references when available. An artifact can retain only part of an otherwise fully captured stream. `artifact://<sha256>` references survive compaction; `read` retrieves retained line ranges (`artifact://H:50+20`), tail lines (`artifact://H:-20`), exact base64 byte pages (`:bytes=O+N`; `:bytes=O` reads to the end, each page bounded only by the reply budget and continued from `next_offset`), lifecycle records (`:info`) and human annotations (`:annotations`). To put retained bytes back into a file without copying them through a reply, use eval: `dial.writeBytes(path, dial.readBytes("artifact://H"))` (up to 1 MiB; `writeBytes` only creates). Abandoned temporary spools are removed.
    Complete artifact-backed Cargo/Rust test output can omit recognized build progress and passing
    test lines even when the command fails, preserving diagnostics, failures, totals and status.
    Completed background reads/notifications use the same minimizer only for untouched whole
    captures; partial/delta, explicit tails and PTY output are not classified as complete runs.
    Desktop’s Changes view skips ignored top-level folders when looking for nested repositories.
    Open a repository in an ignored folder directly to see its status. Temporary Git index locks
    do not trigger refreshes, but staging, commits and branch switches still do.

    Large Git status results return exact XY counts and 20 bounded path samples with full output
    retained in an artifact. `git` action `status` accepts either `path` or a nonempty `paths` list (literal paths, for Git and jj); incomplete capture
    refuses exact counts, and unavailable/incomplete artifact retention falls back to raw output.
    For lost Git work, `git` action `reflog` returns recent HEAD movements (default 20 entries,
    at most 50 with `limit`), including abandoned detached-HEAD commits. Use this evidence to
    identify the user's work rather than assuming a larger dangling commit chain is the target.
    The action is read-only and retains the normal Git configuration safety guards.
  - `bash` runs in the project root (`cwd` selects a subdirectory; no `cd <root> &&` prefix needed). `background: true` starts a job at once; when the command sends its output to a file, or runs a fixed `sleep` of 10 seconds or more beside forked work, the start notice (and a timed-out `bg wait until=`) says that `until` matches only the job's own output and that the sleep delays its exit. An unattended print run (`dial -p`, piped input, `dial review`) reports a still-running job started with `background: true` at once, and waits at most 60 seconds for a command Dial itself moved to the background, before asking the model to keep it with `bg` persist=true, wait for it with a bound, or stop it; a service that never exits no longer holds the run until `--max-time`. After that notice, a later reply is not sent back to the model just to restate the same running job, so the run moves on to its completion checks instead of repeating its answer until the deadline. By default (`[shell] auto_background_secs = 0`) eligible commands with job control move to `bg` after 60 seconds (30 for `check:true` without `timeout`). Unattended commands with explicit timeouts and sessions without job control keep their timeout policy. A positive value sets the handoff threshold for both. A `timeout` shorter than the threshold kills the command; a longer one does not hold the model past the handoff, and the job runs on. When `bg` is loadable but not yet offered (lean and local routes whose core budget leaves it out), a command that becomes a background job, including one started with `background: true`, loads `bg` for the next request, so no separate `tool_load` call is needed. Completion is delivered to the model in the next request, and a `bg wait` that sees the job exit returns its unread output, so no separate `bg output` call is needed. A non-service job that exits successfully before an `until` pattern or port is established is reported as finished, not as a failed wait; a nonzero exit or a service exit is still not ready. A foreground command's result names entries it created directly in its working directory (Dial's scratch directory excluded), so build products and scratch files left behind are visible. Pending bash jobs return control to the model rather than silently blocking completion; continue independent work or explain what is pending and use a bounded `bg wait`. Ordinary agent waits yield on actionable job or worker events and default to 60 seconds for noninteractive session jobs. See [background services](background-services.md) for input, readiness and exit-only bounds. Job output has its own live transcript panel; `bg output` and artifacts retain the captured output. Read-only job waits do not hold the workspace mutation lock. `bg` remains available subject to the session's mode and tool allowlist.
    `pty: true` allocates a terminal at launch and immediately returns a managed `bg` job handle, reusing the existing terminal runner. Use `bg input/output/wait/resize/kill` with its name. PTY mode rejects explicit `timeout` and `session`, has no implicit process deadline, and honors `--no-pty`; it never retries or converts an existing pipe command. Omitted or false `pty` retains ordinary captured execution. See [shell interactive programs](shell.md#interactive-programs).
    Background observation success is separate from child execution success: a successful wait
    can report a nonzero child exit, and a readiness deadline can return an unsatisfied observation
    without claiming that the child failed. Controller-owned process and observation facts are
    preserved independently of output text.
    Use `write`/`edit` for hand-authored source/config changes. A permitted build or computation
    may write its requested derived artifacts directly (for example, computing and serializing
    a CSV in one command), avoiding transcription of intermediate values. This distinction does
    not expand path access, approvals or authorization to rewrite source files.
  - Bash interceptor (`[bash_interceptor]`, on by default in `hint` mode): a command that is only a duplicate of a dedicated tool (`cat`/`head`/`tail` or `sed -n 'A,Bp'` → `read`, read-like `sqlite3` opens and `xxd`/`hexdump`/`od` → `read`, `grep`/`rg` → `grep`, `find -name` → `glob`, `sed -i`/`perl -i` → `edit`, `echo >` → `write`, `nohup`/`&`/dev servers/watch mode → `bg`) still runs, and its result gains one `[hint]` line naming the tool. A successful command that only prints files (`cat`, `head`, `tail` or `sed -n 'A,Bp'`, one or several, also with a leading `cd DIR`, `echo` separators, `| head` or `| cut -c1-N`) is instead shown as the equivalent native reads, with line numbers, edit tags and the read limit. Lines shortened by `cut` are shown whole. This needs `read` to be available, no tool hook on `read` or `bash`, the same path rules and sandbox limits as a read for every file, and files that still reproduce exactly what the command printed. A batch must also fit the limit. Otherwise the whole shell result is kept. Searches (`grep`, `rg`, `find`) always keep their own output, because `search` can match differently. The `sqlite3` hint covers a bare database or a `SELECT`/`PRAGMA`/dot-command without `-readonly`, since a writable open can merge and delete the `-wal` file; writes and `-readonly` opens are left alone. A leading `cd DIR &&` and trailing `| head`/`| tail` count as part of the duplicate. A compound command (`;`, `&&`, newlines) whose every segment is a lookup that `read`/`grep`/`glob` cover (literal `echo`/`printf` separators and a leading `cd DIR` aside) gains one line suggesting parallel tool calls in one response instead (`read` takes `paths`). When every part translates faithfully, the line instead holds the exact `read` and `search` calls to send, with paths resolved from the command's directory and `grep` patterns rewritten for `search`; trailing `| head` and `| cut -c` stages are allowed here because they only shorten the display. Shell sessions and custom `patterns` keep the general line. Mixed batches, other pipes into other programs, redirections, heredocs and `find` with `-exec`/`-delete`/time or size predicates are left alone, since one batched call saves model round trips. A hint names a tool only when the current request offers it. `gh run view|list` or `gh pr checks` output that still shows an unfinished run (or a `sleep` loop around them) gains a hint to wait once with `github` op `run_watch`, the `bg` GitHub watch (`github_repo` with `head_sha`), or `gh run watch <id> --exit-status || gh run view <id> --log-failed` plus `bg` `wait`, instead of polling. The watch output is not redirected, so a failed run returns its failed-job logs. `mode = "block"` refuses any command with a matching segment; `enabled = false` turns it off; `patterns` replaces the built-in rules. User `!` commands are never intercepted.
  - A failed command that names a source location is followed by an excerpt of that source. Dial adds up to two functions the failing code names, taken from the same file or from files changed this turn, and marks the lines changed this turn. A name with several declarations is left out. For a declared check it also reports whether the check passed before this turn's changes, or `unknown`. Each file needs the same permission as a read; any `read` hook turns the excerpt off.
  - SQLite WAL guard (independent of the interceptor): before a recognized literal writable `sqlite3` open, Dial checks for WAL data SQLite could discard, including a damaged header, broken checksum chain or uncommitted tail. Listing the WAL or mentioning `mode=ro` in SQL does not make an open safe. Explicit read-only opens and direct WAL replacement followed by `&&` are left alone. This is not a sandbox for arbitrary scripts or dynamic paths. Prefer native `read`: even `sqlite3 -readonly` can create a shared-memory index, and immutable mode ignores WAL. Use the CLI on a consistent disposable copy, not recovery originals.
- Native tool calling over streaming. When a local server does not parse tool calls itself, Dial reads the text formats local models emit: `<tool_call>` JSON (Qwen/Hermes), GLM `<tool_call>NAME<arg_key>…</arg_key><arg_value>…</arg_value></tool_call>` pairs (values are raw text, like Qwen3-Coder's), Qwen3-Coder `<function=…><parameter=…>` XML, DeepSeek `<｜tool▁call▁begin｜>function<｜tool▁sep｜>NAME` with a ```` ```json ```` argument fence, Kimi K2 `<|tool_call_begin|>functions.NAME:IDX<|tool_call_argument_begin|>{…}`, Mistral `[TOOL_CALLS]`, Llama 3 `<|python_tag|>` and gpt-oss harmony `to=functions.…` messages. An unreadable block becomes a malformed call that is reported to the model and never executed. The `<｜tool▁calls▁begin｜>`/`<|tool_calls_section_begin|>` section markers around them are removed with the calls. On loopback and private endpoints, a well-formed call that closes the reasoning of a reply with no answer text (inside an unclosed `<think>` block, or a server's reasoning field) is lifted too; reasoning that continues after the call, cut-off calls and fenced JSON examples never run. A reply that still holds the opener of one of these forms and names an offered tool, or a JSON `name`/`arguments` object (also in a code fence, with any spacing) naming one, is treated as a tool call written as text and gets the usual constrained retry or nudge. Tool names are matched after dropping a namespace prefix (`functions.`, `default_api.`, `tools.`) and a `:N` call index; a name that differs from exactly one offered tool only in case or `-`/`_` resolves to it, and ambiguous names stay unknown. On loopback and private endpoints, a reply whose whole text is a list of pythonic keyword calls to offered tools (`[read(path="a.rs")]`, optionally inside `<|python_start|>`…`<|python_end|>`) is lifted too; positional arguments, unknown tools and any other text keep it plain text. Such a reply is streamed before it is lifted.

**Safety**
- **Approval modes.** `readonly` restricts tools to reads. `ask` asks before edits, shell execution and operator tools. `write` allows workspace edits and non-destructive commands, but asks before destructive, privileged or outside-workspace actions. `auto` (Full auto, also `-y`) runs ordinary structured calls, grants ordinary directories and approves application watches without prompting. **`yolo` runs eligible calls recovered from model text without prompting**: a model-written example can become an action. Choose it with `/approval yolo` or `--approval yolo`. Deny rules, plan mode, sandbox restrictions and separate human-only approvals still apply. Without an interactive approval surface, calls that require human consent are refused.
- **Always allow.** On an eligible prompt choose **Allow once**, **Always allow this session**, or **Always allow this project**. The prompt shows the exact scope; a project grant asks for confirmation and survives restarting Dial. A shell grant covers a plain command prefix, not the whole shell, and cannot authorize a destructive form. The project choice saves only that grant, not other session-only permissions. Open `/permissions` to manage rules.
- Shell sandbox (macOS `sandbox-exec`, Linux/WSL2 bubblewrap, Windows Low integrity or AppContainer; fails closed): `off` (default) runs commands unconfined; `dev` can read most of the machine but never `~/.ssh`, `~/.aws`, cloud/keychain dirs, credential files that exist (`~/.config/gh`, `~/.git-credentials`, `~/.config/git/credentials`, `~/.netrc`, `~/.npmrc`, `~/.pypirc`, `~/.gem/credentials`, and `~/.cargo/credentials.toml` except on Linux, where `~/.cargo` is mounted read-only for toolchains) or dial's own state, writes only the project (plus configured `extra_write`), secret-looking environment variables are dropped; `strict` is workspace-only with no network. On Windows, `dev` with network allowed runs commands at Low integrity, which confines writes but not reads or network; `strict`, and `dev` with `allow_network = false`, run them in a per-project AppContainer, which also confines reads and network but cannot reach loopback. `network_allow`/`network_deny` domain rules are refused there, and the labels and access entries Dial sets on folders persist (see [Windows](windows.md#security)). `sandbox-exec` is deprecated and this is not a security boundary against a determined local attacker.
- Git metadata stays read-only inside writable roots in `dev` and `strict` on macOS and Linux: each root's existing `.git` (directory, `gitdir:` file or symlink), a linked worktree's git directory and its common directory when they lie inside a writable root. Sandboxed commands can read it (`git status`, `git diff`, `git log` work) but cannot change hooks, config, refs or the index, because unsandboxed `git` would later run what they planted. Commit, stage and switch branches with the `git` tool, which asks for approval. `git init` in a directory without `.git` still works. Nested repositories and submodules below a root are not covered, and on Linux a symlinked `.git` is protected through its target only. To let sandboxed commands write Git metadata, list it in `sandbox.extra_write` (for example `extra_write = ["/path/to/project/.git"]`).
- Per-domain network rules: `sandbox.network_allow` and `sandbox.network_deny` take host patterns, `example.com` (exact), `*.example.com` (subdomains, not the apex), `*` (any) or an IP address. When either list is set and the sandbox allows network, sandboxed commands get no direct network. On macOS the profile permits only the loopback port of Dial's filtering proxy. On Linux the command runs in its own network namespace and a small bridge (Dial re-executed with `--dial-net-bridge`) forwards `127.0.0.1:3128` in that namespace to the proxy's Unix socket. `HTTP_PROXY`, `HTTPS_PROXY`, `ALL_PROXY` (and lowercase forms) point at the proxy, and `NO_PROXY` is cleared. The proxy handles `CONNECT` and plain `http://` requests. It answers `403` (header `X-Dial-Sandbox: network-policy`) for a host that the deny list matches or that the allow list (when set) does not, and for a host that resolves to a loopback, private, link-local or other non-public address, unless that exact host (no wildcard) is in the allow list. Deny wins over allow. Clients that ignore proxy variables, and non-HTTP protocols such as raw SSH, cannot connect. Rules are fixed when the session starts. The `bash` tool and durable background jobs use them, while Dial's own `web_fetch` and model traffic do not.
  Malformed proxy request targets, including Unicode at a scheme boundary, receive HTTP `400` rather than terminating the connection handler.
- In Desktop, **Settings → Boards & VMs → Serial console** opens Boards and groups the sandbox’s USB serial permission there. **VM picker** on the same page opens the App panel’s VM picker. Neither shortcut connects to a device, starts a VM or grants access.
- Both tabs remember shortcut visibility on this device, independently of access permissions. Boards can include non-USB ports and use custom baud and line ending defaults when neither saved device settings nor a board profile applies. The VM picker can list either provider first and expand setup checks without selecting a VM.
- USB serial boards: `sandbox.serial_ports = true` lets sandboxed commands open USB serial adapters, so `arduino-cli upload`, `esptool`, `idf.py flash`, PlatformIO and a serial monitor (`pio device monitor`, `screen`, a Python `pyserial` script, usually as a `bg` job) can flash Arduino and ESP32 boards and read their output. Only USB serial adapters are opened, never other devices: on macOS `/dev/cu.*` and `/dev/tty.*` named `usbserial…`, `usbmodem…`, `SLAB_USBtoUART…` or `wchusbserial…` (FTDI, CH340, CP210x and native USB CDC boards), matched by name so a board plugged in mid-session works; on Linux/WSL2 the `/dev/ttyUSB<n>` and `/dev/ttyACM<n>` present when each command starts, and you still need the usual device permission (for example the `dialout` group; WSL2 needs `usbipd` to attach the board). Bluetooth and debug-console ports stay closed. With the sandbox `off` (the default) commands already reach serial ports and the setting changes nothing; Windows COM ports are not affected. Dial has no built-in serial tool: it uses the board's command-line tools, which must be installed.
- Checkpoints: file edits made through Workspace tools (write, edit, ast_edit and similar) are journaled per turn. `/undo` restores the files linked to the last conversation turn and then drops that turn; `/undo n` selects the last `n` conversation turns, including read-only turns with durable empty checkpoints. `/undo files [n]` instead restores the last `n` file-changing checkpoints (one by default) and keeps the conversation. Legacy, missing or foreign/forked checkpoint links are refused rather than guessed. Both forms expose restoration warnings; incomplete `/undo` keeps the conversation and durable restoration progress for an inspected retry, although some files may already have changed. Branch-admission hooks run before restoration. Shell commands and approval-requiring extension calls, including `git` switch and branch creation, are uncheckpointed: review them with staged and unstaged Git diffs. Opt-in [`shell.undo_snapshot`](shell.md#undo-for-shell-changes) checkpoints the project files a `bash` command changes.
- `/undo files` refuses an unreadable or missing manifest encountered while selecting checkpoints, before restoring any files. Checkpoint discovery also refuses directory-read errors and numeric entries that are symlinks or non-directories. Conversation undo and selective restore fail closed when the relevant checkpoint inventory cannot be read; repair the checkpoint storage before retrying.
- Durability: edits, checkpoint records, session journals and tool-output artifacts are flushed with the platform's ordinary `fsync`. On macOS this no longer forces `F_FULLFSYNC`, so a power loss can drop writes still in the drive's cache; process and kernel crashes are unaffected. Checkpoint snapshots, manifests and revision copies are published before the edit proceeds and flushed in the background; Dial waits for that flush before the next turn and before `/undo` or `/undo files`. A snapshot cut short by a power loss is detected by its recorded length (or, for `revert_edit`, its digest) and refused rather than restored.
- Configuration, state, memory, sessions and evaluation data live under `~/.dial` (or `DIAL_HOME`). You can run Dial from your home directory without relocating this storage: native file tools and sandboxed commands exclude the private tree, even when it is inside the workspace. Starting a workspace inside the private tree itself is still rejected. Shell sandbox `off` remains an explicit isolation opt-out.
- Linux/WSL2 masks existing private paths inside writable roots. If a denied path there does not exist (for example a credential directory directly under HOME), sandboxed commands still fail closed rather than creating host directories or risking disclosure of credentials created later. This restriction does not apply to macOS.

**Context**
- Project files: `AGENTS.md`, `AGENTS.local.md`, `CLAUDE.md`, `.cursorrules`, `.dial/AGENTS.md` up to the git root (`GEMINI.md` or `.gemini/GEMINI.md` at the root as a fallback); `context_files.extra` adds plain file names read beside each. Linked worktrees also read the primary checkout's instruction files; OpenCode `instructions` entries from `opencode.json` (or `opencode.jsonc`, with comments and trailing commas) are read from the project root; `COPILOT_CUSTOM_INSTRUCTIONS_DIRS` directories contribute their `AGENTS.md`. `~/.dial/SOUL.md` for identity; `.dial/SYSTEM.md` / `APPEND_SYSTEM.md` overrides. Instruction files appear under one `Project instructions` heading, each wrapped and attributed by path; the model follows them for work in the repository, below the user's direction and operator guidance, and they never change approvals or the sandbox.
- `@file`, `@dir/`, `@diff`, `@staged` references in messages.
- Skills (`.dial/skills/<name>/SKILL.md`, `~/.dial/skills`, agentskills.io format) loaded on demand; the agent can create and refine them (`skill action=create/update/delete`).
- Provenance memory lives in private `$DIAL_HOME/memory.sqlite3`. One `memory` tool takes a required `action`: `recall`, `retain`, `update`, `forget`, `history` and approved `import`, supporting project/global scope, source/session provenance, revision-checked corrections (`update` by the id and revision `recall` returns) and expiration. `recall` and `history` need no approval; the other actions follow the normal approval policy. `memory` is offered by default. Relevant bounded entries are retrieved on demand with lexical BM25 ranking. Legacy `MEMORY.md`/`USER.md` import is explicit (`confirm=true`) and preserves originals; old configuration tool selectors (including the former split names `recall`, `retain`, `memory_update`, `forget`, `memory_history`, `memory_import`) are migrated to `memory`, not kept as executable aliases, and recorded calls under those names resume as `memory` calls with the matching action. Forget is logical redaction, not forensic disk erasure.
- Task navigation reuses the codebase index through `memory` with `store="codebase"`,
  `action="navigate"`, a task `query`, and optional `max_bytes` (or the loadable
  `codebase_memory` action directly). A packet names up to three ranked owner candidates, up to
  eight outline rows per fresh owner and four related lexical hints. Source-byte freshness is
  checked for the retrieval; stale/missing owners have no symbols. Related hints are identifier
  or import mentions, not resolved consumers. Recorded check metadata is not a current pass and
  unavailable check commands remain explicitly unknown. The packet is bounded, grants no edit
  access, and does not turn on ambient retrieval or change its default.
  A saved behavior finding can also supply one compact owner/check locator. Use a descriptive
  topic and separate summary lines ``Owner: `identifier` `` and ``Check: `test_identifier` ``;
  cite both source files. `navigate` and opt-in ambient retrieval re-resolve each unique named
  declaration against the cited bytes. This also works with partial project coverage: only the
  two locations, not the saved conclusion, are returned. Changed or ignored cited sources,
  ambiguous declarations and invalidated findings cannot supply this locator. In the ambient
  brief a matching locator replaces broader context rather than increasing the byte budget.
- **Saved codebase understanding.** Dial automatically builds a project-scoped source map in private `$DIAL_HOME/projects/<identity>/codebase.sqlite3`, outside the repository. It records file outlines, actual syntax declarations, imports, module documentation and bounded manifest/README excerpts; unchanged file hashes reuse saved outlines across restarts and new sessions. Each turn refreshes changed sources in a background worker. With `[codebase] ambient_context = true` (off by default) a bounded, task-relevant brief is attached to each user message, keeping the system prompt stable, with no extra model request: only entries whose cited sources still match their saved hashes (at most four findings with clipped summaries, source paths and revisions as links; outline lines matching the task as `path` + `line: text`), stale findings named but never summarized, no directory inventory, and a reminder that the user's message and constraints take precedence and that the brief grants no edit access. With it off (the default), retrieval is left to the loadable `codebase_memory` tool. The brief is capped by `efficiency.ambient_context_bytes` (default 8 KiB). Independent child agents reuse the same map. Agents save deeper responsibilities, relationships, entry points and check commands with `codebase_memory` `action="remember"`, a `topic`, factual `summary` and 1–8 supporting `sources` paths. Findings carry source hashes, the originating parent session and a revision; changed, removed or inaccessible sources withhold the old summary and expose the topic/revision/paths for targeted refresh. When every cited source is gone, architecture sections and findings are shown compactly (identity, revision, status and how to invalidate/forget or re-synthesize) without source or dependency path lists; saved findings are never deleted automatically. These are agent observations, not independent verification proof. `action="recall"` retrieves more; `refresh` updates the map and drops index entries for deleted files even when a scan is partial; `forget` removes a topic. Updates and forgetting require the observed `expected_revision`; a new topic defaults to 0. Cache operations do not edit project files or require a project mutation approval. The automatic map respects ignore rules and excludes generated directories, links, binary and oversized files; copied text uses the existing secret/instruction screening. In projects with 20 or more indexed files, a brief names at most three source files, and only files the message names or that match it on words few other files use; otherwise it adds none. Each scan reads at most 2,048 new or changed files, 16 MiB and three seconds, with partial coverage reported, and the map holds up to 20,000 files; files over 256 KiB are omitted and at most 128 findings are saved. Source outlines are structural excerpts, not a complete call graph or generated architectural explanation. Default turn context is 8,000 bytes. Configure `[codebase]` or `/settings` → Models → Project understanding; disable it with `enabled=false`. Sealed evaluations receive no persistent project knowledge.
  In the ambient brief a source appears only when the task names it, a distinctive path word matches, or an outline word matches (two outline words when the task has more than six words, since a long prompt shares some word with almost every file). Path words shared by more than a fifth of the indexed files (such as `crates` or the project name) and generic ones (`src`, `mod`, `tests`) do not count, and a generic file name such as `mod.rs` or `tests.rs` counts as named only together with its directory. Test, benchmark and fixture sources must be named, or the task must mention tests or benchmarks and match their path. Explicit `codebase_memory` recall keeps the complete view.
- **Symbol index.** With `[codebase].enabled` (the default), Dial keeps every function, type, constant and macro it can parse, with its lines, signature, owner and comment, plus the names each file uses, in private `$DIAL_HOME/projects/<identity>/symbols.sqlite3`. A background worker updates changed files at the start of each turn, without model calls. It reads Rust, Python, JavaScript/TypeScript, Go, C/C++, Java, Kotlin, Scala, C#, Swift, Ruby and PHP files up to 1 MiB and skips ignored files.
  - `search` action=ranked adds up to six matching declarations with the files that use them.
  - `memory` with `store="codebase"`, `action="impact"` lists the code that uses a declaration (`query`, such as `Queue::push`) or the declarations of changed files (`sources`).
  - `memory` with `store="codebase"`, `action="unused"` lists possibly dead code: declarations with no use found, then those used only by tests. `sources` limits it to files or folders. It refreshes the index first, then searches the text of project files up to 1 MiB, so a name that appears only in a comment, a string or a file it cannot parse (such as `.vue`) is shown with that location. Tests and `#[cfg(test)]` code, code registered by an attribute or decorator, trait and base-class members, entry points and names under three characters are counted, not judged. A name shared with used code is never listed, and other projects that use public items are not visible, so check each result before deleting it.
  - Uses are matched by name, not resolved by a compiler. For a name declared in several places, only files that also name its type or module are listed, and the rest are counted. Files shown are re-read first if they changed on disk.
- **Code change history.** With `[codebase].history = true` (the default), the end of every turn that changed project files records one version per file in private `$DIAL_HOME/projects/<identity>/history.sqlite3`: a unified diff from the file's content before the turn's first write to its content when the turn ends, with the git branch (or `detached@<sha>`), the prompt that produced it, the session and the turn number. No model calls are made. Diffs are redacted for recognized credentials and capped at 32 KiB each (`[diff truncated]`); binary files record only that they changed; private paths (`.env*`, `.git`, `.dial`) and files in added directories are skipped; the oldest versions beyond 5,000 are pruned. The loadable `code_history` tool searches these across sessions: `action="search"` with `query` words (full-text over path, prompt and diff; newest first without a query) and optional `path` (file or directory) and `branch` filters, and `action="show"` with an `id` for one diff. `/code-history [words] [path:<p>] [branch:<b>]`, `/code-history show <id>` and `/code-history clear` do the same in the terminal. In Desktop, `/code-history` lists results that open the diff or the chat that made the change; clearing stays in the terminal. Only changes made through Dial are recorded, so history is not a substitute for `git log`; results describe past versions, not the current file.
- Sessions: exclusive-writer JSONL with crash/durability reporting, resume/fork, branch-aware rewind, configurable atomic compaction and full-text `session_search`. Read-only snapshots never claim mutation ownership; experimental notes/reset records remain branch-local.
- Historical evidence stays append-only. The request context is a projection of it, built to keep the conversation prefix byte-identical from step to step so a provider or local server can reuse its prompt cache: recalled notes are stored with the user turn they were recalled for and placed ahead of its text, a superseded read becomes a fixed placeholder once (and only while little text follows it, or when the context is filling up), and under context pressure old, large `read`/`grep`/`glob`/`find`/`bash`/`lsp`/web results outside the newest fifth of the window are replaced once by a pointer to their full text (`read` on the `artifact://` URI retrieves it; such retrievals are never pruned themselves). Mutation results, todo and memory updates, and small results are never replaced. `working_state` preserves explicit goals, constraints, decisions and unfinished work; compaction also carries the original goal and evidence references. Agent notes are not verification proof.
- The durable working state is kept with `todo` ops `state_view`, `state_update` and `state_patch`
  (the former `working_state` tool's `view`, `update` and `patch`; the fields go in `state`). Saved
  tool lists, `--tools working_state` and resumed sessions select `todo` instead. `state_update`
  replaces ordinary notes but preserves omitted deliverables and their runtime provenance.
  `state_view` returns a revision; `state_patch` requires `expected_revision` and preserves every
  omitted field, refusing stale writes atomically. A malformed state op is refused with the full
  state contract.
  Optional addressable `claims` carry `id`, `text`, `status` (`unverified`, `supported`, `retracted`,
  `superseded`) and `source_refs`; even `supported` is a model assertion, not verification proof.
  State is limited to 32 KiB and 64 claims. Compaction carries an exact machine-readable projection
  of the current request, original goal, working state, todos and evidence-index ownership outside
  lossy summary prose. Oversized critical contracts fail explicitly without committing compaction
  rather than dropping constraints; historical working-state tool calls remain compatible and inert.
  Optional `deliverables` (up to 32) links concrete outcomes (`id`, `description`, `status`) to
  model-reported `evidence_refs`: open, in-progress and blocked outcomes prevent completion;
  removing, cancelling or redefining an outcome requires explicit human scope confirmation through
  the existing question surface. Refusals, timeouts and unattended surfaces preserve the entire state.
  Confirmed redefinitions reopen the obligation and clear old evidence. Runtime-owned provenance and
  confirmation receipts cannot be supplied as model arguments; legacy cancellations without a receipt
  still block completion. Satisfied outcomes require references. A `check:<name>` reference
  must resolve one selected/configured check with a current passing observation; missing,
  stale, failing, unavailable or unknown linked checks block completion without executing them.
  File/artifact references remain unverified model claims merely by being named. Operator-owned
  `verification.requirements.<id>.deliverables` mappings independently require every mapped check
  and visual obligation to be current before a deliverable claimed `satisfied` can complete, even
  with `strict_requirements = false`. Omitting a `check:` reference or citing an unrelated pass
  cannot bypass that contract. Completion evidence keeps claimed status and references separate
  from controller acceptance (`observed`, `needs_verification`, or `unassessed` without a mapping),
  without treating omitted requirements as delivered.
  Runtime user-message provenance (original text, journal ID and turn/steering origin) survives
  goal continuation and critical carry separately from working-state assertions. Earlier overflow
  is explicit; recover missing scope from session history. Harness continuations never replace
  the current user instruction.
- Custom slash commands: `.dial/commands/*.md` (`$ARGUMENTS`, `$1`…`$9`; a digit that starts a longer number, such as `$5.00` or `$10`, stays literal).
- In Desktop, `/relay status`, `/relay start [ADDR]` and `/relay stop` manage the same relay as Settings → Integrations, not one started by another terminal. Desktop asks before exposing the relay to other machines or stopping it.
- Session commands include `/help /new /sessions /resume /fork /tree /label /rename /export /copy /plan /permissions /cost /compact /undo /todo /skills /memory /commands /search /approval /context /improve /understanding /reasoning /thinking /exit`. `/advisor on|off` controls coach-role review of each turn (`--advisor`), and `/external-thinking on|off` controls the private scratchpad (`--external-thinking`). CLI maintenance runs in the background with its output in the transcript: `/gc [apply]`, `/anonymize [SESSION] [-o PATH]`, `/images [status|doctor|probe|purge]`, `/update [VERSION]` (then `/restart`), `/benchmark [flags]` and `/schedule list|add|remove|log|run`. `/relay start [ADDR]|stop|status` runs a local collaboration relay for `/collab`, and `/hooks` lists the configured lifecycle hooks and the config file that defines each one. Independent supported read tools run concurrently with mutation barriers and ordered results; read-only `bash` commands (the safe-command gate) join those groups unless they set `session`, `pty`, `background` or `async`, which stay serial. Interrupted tool-call groups are closed with explicit results for safe resume; automatic compaction is announced. Process startup and non-cancellable external tools may still delay interruption.
- `dial gc` reclaims disk space and only reports until `--apply`. With no sweep flag it removes unreferenced artifact blobs, archives cold sessions and checkpoints SQLite WAL files. Opt-in sweeps delete history: `--stale` (dangling artifact records), `--subagents` (worker transcript directories) and `--orphaned-projects` (other projects' Dial state whose project directory no longer exists). The last two delete only directories with no file changed for `--prune-after-days` (default 30); the current project and projects whose directory is unknown are always kept.

## Desktop window targeting and recovery

The host `computer` tool defaults to **background first**. Dial prefers accessibility
actions, then background window input. If neither works, Dial checks for partial
effects and requests foreground control if needed. It verifies the result and
returns to background work when possible. No separate desktop is required.
Use `/computer status` to check the mode.

To forbid interactive fallback, enable **Tools → Computer use → Background only**
(`computer_background_only = true`, default `false`). This restricts the tool to
inspection and accessibility actions such as `ref.press` and `ref.setValue`.
Apps can still activate themselves or open dialogs. The setting does not enable
the integration or change approvals. The interactive routes below require this
restriction to be off.

For predictable, authorized steps in one window, the direct `window` → `act.background`
call takes a single array argument. JavaScript and Python Eval expose the same method:

```js
await win.act.background([
  { action: "fill", elementQuery: { title: "Search" }, value: "example" },
  { action: "press", elementQuery: { role: "button", title: "Find" },
    expect: { elementQuery: { title: "Results" } } },
]);
```

The worker validates all 1–4 steps first. Each uses a fresh accessibility query and
checks the window, process, title, bounds and focus state. No foreground grant is
needed for this AX-only route. Only a verified step advances; a failure does not
undo earlier actions. Inspect the result before continuing with the first unfinished
step. Never batch across a confirmation. Verification probes immediately, then backs
off from 10 to 100 ms unless a fixed polling interval is requested.

`win.observe({preferAx: {title: "Search"}})` returns up to two matches with an
ambiguity flag. No match triggers a window preview; errors are not treated as misses.
Normal `observe()` overlaps PNG encoding with accessibility inspection. For navigation,
`screenshot`, `observe` and `zoom` accept `{preview: true}` to cap images at 1280×896
or the lower session limit. Displayed previews omit the temporary file and path;
identical consecutive previews of the same frame geometry share one image within
a run. Silent and ordinary captures still produce files. Use `zoom` for small details.

The `computer` tool distinguishes a running application from an available target window.
On macOS, discovery lists at most 48 on-screen, shareable windows. Hidden/minimized windows,
other Spaces and capture policy can exclude a window; absence does not prove it closed or
justify reopening the app. Explicit IDs use targeted lookup rather than that list cap, but
still require an available, capturable window. Refresh discovery and verify the intended
target; never replace a missing main window with an application's popup.

On Linux, an empty `WAYLAND_DISPLAY` does not select Wayland: a nonempty `DISPLAY` selects X11.
If `XDG_SESSION_TYPE` identifies a Wayland session, X11 still cannot observe global Escape.
On Windows, `computer.clipboard` preserves Unicode text and line endings. Embedded NUL is not
representable in Windows clipboard text; writing it fails without replacing the clipboard.

Dial uses an **observe → act → verify** loop when a window-scoped method fails. It checks
whether the action already had an effect, then tries a different supported method. With
approved task-scoped control, Dial can use a fresh desktop screenshot, mouse, and keyboard
to navigate visible UI, then verify the exact target before sending app input. It does not
guess at ambiguous controls or replay input that might already have landed.

Windows can refuse to foreground a window even after you approve task-scoped control.
For `win.raise()` or window input that needs foreground focus, Dial then flashes the target's
taskbar button and waits up to 8 seconds. If that times out, the window-scoped action stops
without sending input. Dial can try the authorized desktop route; selecting the flashing
button yourself is still an option if Dial cannot reliably switch to the window.

On macOS, physical keyboard, button, pointer or scroll input during foreground
control interrupts the operation and releases task control. The Escape monitor
observes motion only during foreground input. This is not a global pause between
actions, and cannot undo input already delivered. Inspect the result before retrying.

Background keystrokes on macOS are process-routed, not reliably window-routed. A non-minimized
sibling (including a password-manager popup) therefore causes a safety refusal. Prefer an
exact-window accessibility action; otherwise use authorized foreground input on the original
window. A listed `focused` flag alone does not make process-routed keys safe.

Native menus support `win.menu.select(["File", "New Tab"], {takeover: true})` for explicit
foreground recovery after a background key-context refusal. Omitted `takeover` follows an
acquired task-control grant, otherwise it defaults to background; explicit `false` remains
background. macOS must establish that exact native window as key before traversal and again
before command dispatch. There is no implicit escalation, sibling substitution or retry.
Foreground input and task-control acquisition retain normal interactive approvals; menu
commands with consequential effects require user authorization. If delivery or restoration
may already have occurred, inspect the target before retrying rather than duplicating a command.

`win.ax()` still returns text. `win.ax({format:"json", all:true})` returns that text,
`nodeCount`, `truncated`, `skipped`, and preorder `nodes` with `depth`, `parentRef`, `ref`,
`role`, `nativeRole`, raw labels, `value`, `actions`, geometry and state. Use `all:true` to
keep intermediate containers. Default budgets are 800 visited nodes and depth 24; `maxNodes`
and `maxDepth` are capped at 5,000 and 128. A truncated traversal or skipped subtree cannot
establish absence. `pageState.status` is a hint (`crashed`, `error`, or `unknown`) with bounded
`evidence` from common English error headings or text. Content can spoof these hints;
unknown does not mean healthy. Nothing reloads or closes automatically. Use
`win.axQuery({role:"tab",limit:10})` for flat raw matches instead of handles.

`el.activate()` dispatches a semantic press once. A `dispatched` receipt is **not** verification.
For a window ref, `el.activate({expect:{selected:true,timeoutMs:1500}})` checks fresh selection
state (`AXSelected`, UI Automation selection item, or AT-SPI selection); unavailable state is
null, not false. If selection is unavailable, inspect `value()` first and use `elementValueEquals`
when appropriate, or use `windowTitleContains`. `elementFocused`, `selected` and `elementValueEquals`
check the same ref unless `expect.elementQuery` names a different postcondition target (first
match). The verification timeout is 50–60,000 ms, default 3,000. The result is `verified`,
`not_applied`, or `unknown`; inspect fresh state on uncertainty, never blindly retry.

Only `el.activate({fallback:"click",expect:{windowTitleContains:"Report"}})` explicitly permits
a click instead of press when the macOS element positively advertises actions but no `AXPress`.
It requires the same enabled ref in its original window and an exact center hit-test before
sending background pointer input without takeover. It never retries a failed press, never opens
an alternative menu, and is blocked in background-only mode (use `el.press()` there).

Accessibility `find({role})` uses case-insensitive **exact normalized roles**: `tab` is not
`tabgroup` or `table`. Title/value filters remain case-insensitive substring matches. Nodes
advertising actions but no press action include bounded action hints in the text tree.
`win.findOne(query)` (JavaScript) returns the first match or throws naming the query; calling an
element helper on the array from `find()`/`children()` throws with the fix and sends nothing.
Inspect `actions()` before choosing an operation: `AXShowMenu` opens a context menu and must
not substitute for activation. Use the verified element's click or fresh window pixels when
the intended control exposes no activation action. Unsupported actions fail without dispatch.

## Editing grammars and safety

`edit.mode` defaults to `hashline` and accepts `replace`, `hashline`, `apply_patch` and `patch` (the removed `sloppy` value is read as `hashline`). Replace uses
`path`, `old_string`, `new_string` and optional `replace_all`; no `old`/`new` aliases.
Hashline and apply-patch accept one `input` string. Structured patch accepts
`path` and `edits` with `op`, `rename` and `diff`.

A successful edit returns the new tag, the line shifts and the numbered rows around each change. When
the saved lines are exactly the ones sent, the middle of each new block is named by range
(`… lines 3-5 are as you sent them`) instead of repeated; those rows are still edit witnesses. In
`replace` mode an exact replacement returns its totals and positions without the diff. Anything Dial
adjusted (indentation, missing `+` prefixes, formatting, a merge with a concurrent change) is shown
in full, and clients always receive the full diff.

For exact find-and-edit-all within one file, read every matching line and get the file's raw SHA256.
In `replace`, `patch` and `apply_patch` modes it is in the native read or source-excerpt header. In
`hashline` mode the model's copy of that header leaves it out, because edits there use the tag; `read`
with `format: "text"` reports it. Use `edit.modify` (`edit` with `action: "modify"`; native
calls omit `action`) with literal `path`, `old_string`, `new_string`, `replace_all: true` and
`expected_sha256: "<64 hexadecimal digits>"`. This replaces
non-overlapping literal occurrences in the normal editable text (line endings are represented as
LF), with no fuzzy fallback. The digest covers the full original bytes, not just the matching rows.
It does not grant row witnesses. If the file changed, even outside the matched text, the edit
refuses without writing or rebasing. Re-read before retrying; do not drop the digest to bypass
the refusal. The existing unguarded replace grammar remains available with its original
matching rules.

### Concurrent snapshot edits

Agents can read and prepare edits to the same file without claiming it or exchanging coordination
messages. Submit the ordinary `[path#TAG]` patch using the line numbers from that snapshot. Dial
serializes cooperating writers only during the edit call, acquiring every source/destination in
path order before inspecting current content. Unchanged, contiguous anchors are translated onto
the current file; ambiguous placements and overlapping changes are refused, never overwritten.
External editors remain subject to exact filesystem identity checks rather than these leases.

A rejected multi-file batch writes nothing and reports conflicts across files together. Each
overlap includes bounded current context and a fresh tag; unaffected anchors in that file include
snapshot-to-current range/gap mappings. Unchanged previously read rows remain witnesses under the
fresh tag; only complete newly displayed rows gain read coverage. Repair and resubmit the complete
batch, not just the conflicting operation. Omitted or truncated conflict context may still need a
targeted read. Whole-file deletion and changed notebook projections still require fresh reads.

Change notices are deduplicated and bounded. Changes outside observed ranges, including line shifts
that the editor can translate, do not produce notices. Replacements/deletions of observed rows,
insertions inside observed ranges, unavailable files and changes too large to map conservatively
still invalidate context. Notices never grant read coverage. No extra model calls or new tool
arguments are needed; this does not guarantee semantic compatibility between disjoint code edits.

### Editing configuration

```toml
[edit]
mode = "hashline"
fuzzy_match = true
fuzzy_threshold = 0.95
streaming_abort = false
block_auto_generated = true
enforce_seen_lines = true

[edit.model_variants]
"openai/gpt-5" = "apply_patch"
"anthropic/claude" = "replace"

[edit.blackbox]
enabled = false

[edit.auto_repair]
enabled = true
coach = false
```

The mode selects the instructions and argument schema shown for the single `edit` tool, not a
restriction on what Dial accepts. For example, `dial --edit-mode replace` advertises string
replacement, but a Hashline patch using the header from a source read still works. The same
choice is available per model under **Edit style**; neither choice adds tools to the prompt.

Process/CLI pins take precedence over an explicit model-profile `edit_mode`, a learned harness pin,
model selector rules, the applicable local-assistance default, and the global mode, in that order.
Local routes default to `hashline`, the same as hosted routes. An explicit `[edit] mode` still applies
on a local route unless `assistance.local.edit_mode` is set explicitly, which then replaces it.
`assistance.local.edit_mode = "inherit"` makes local routes follow `[edit] mode` instead. When a
local route replaces an explicitly configured `[edit] mode` (and no pin decides), Dial says so once
per session, naming both modes and the `inherit` switch.
Selector matching is case-insensitive; the longest matching substring wins, with deterministic
lexical ties. `--edit-mode` and `DIAL_EDIT_VARIANT` accept all five modes; environment value `auto`
inherits this policy rather than benchmarking or adaptively choosing a grammar. The per-model
Edit style setting shows the inherited grammar without persisting it as a model-specific pin.
`DIAL_EDIT_FUZZY` accepts `1`/`true`/`0`/`false`; `DIAL_EDIT_FUZZY_THRESHOLD` must be finite in `[0,1]`.
Loading a valid saved configuration migrates the old root `edit_mode` into `[edit].mode`;
model-profile and harness `edit_mode` fields remain intentional per-model pins.

Whole-file writes whose bytes already match the existing file are refused without committing a
replacement. Reread the relevant range and make a targeted edit, or check the remaining behavior;
resending identical file contents is not progress. New files and genuinely changed replacements
still use the normal read-witness, approval and transaction checks. An overwrite of a file of 40+
lines that leaves at least half of its lines unchanged succeeds but adds a rewrite advisory naming
the unchanged count and recommending `edit` for further changes, since regenerating a whole file
costs far more output than a patch. The hashline `edit` description shows one call carrying several
operations and several file sections; every planned change should go in one call.

Hashline replacements and deletions (`PUT N.=M`, `PUT N*`, `CUT`) need every target line shown by a
read of the snapshot. A pure insertion names a gap rather than a line, so `PUT >N` is accepted when
line N or line N+1 was shown, and `PUT <N` when line N or line N-1 was shown; only a gap with neither
side shown is refused (the refusal shows those lines and they then count as read).

Source excerpts appended by `glob`/`grep`/`find` previews count as read: a later `read` of rows
they already showed in full, for the same unchanged file, is answered with a pointer to that result
instead of the rows again. When the file has **changed** since a read whose rows are still visible,
the read is a changed-lines delta: the unchanged lines are mapped onto the earlier call with the
same line map that carries edit witnesses across versions. Only the changed lines are read and
sent, followed by a `[Read delta]` note that names the unchanged current line runs and the file's
current `[PATH#TAG]`. The unchanged visible lines become edit witnesses of the new version. Files
with CRLF or BOM, changes too large to map, or an earlier version no longer retained read normally.
`fresh: true` turns off both the pointer and the delta. Each reuse is recorded as a `read_reuse`
event (`pointer`, `delta` or `narrowed`, with covered lines and bytes saved) and summed in the turn's
efficiency report (`read_reuse`, `read_lines_reused`, `read_bytes_saved`). The `read` description
asks for `grep`, `:outline` or `:sym=` first on large or unfamiliar files and targeted ranges
instead of paging.

Replace-mode misses explain themselves: when the first line of `old_string` occurs in the file, the
error leads with that line number before any fuzzy closest match. Identical `old_string` and
`new_string` absent from the file are refused before any search as code the file does not contain
(typically from an earlier refused edit). On files of 40+ lines, an `old_string` covering most of
the file points to `write` for whole-file rewrites, on both misses and successes.

All grammars retain fresh-file checks, complete-target approvals, cancellation and atomic rollback.
Only full verbatim returned read/search lines establish edit witnesses; truncated, skipped,
lossy and declaration-summary rows do not. If the current source has no matching witness, reread
the affected range, then use its new `[PATH#TAG]` receipt for a hashline edit. Generated-file
protection and seen-line enforcement are operator controls, not model arguments. Local punctuation
repair is on by default. Set `edit.auto_repair.enabled = false` to disable it. This setting does not
enable syntax blocking or authorize a coach call. With syntax checking enabled, all local and
hosted models get the same local repair attempt when a native `edit` or text `write` breaks
a previously valid file in a high-confidence grammar. Dial can restore one lost
closer, comma, semicolon or colon, or correct a mismatched closer. The unchanged suffix and
original grammar must identify the position and the same construct. Only supported single-line
leaf substitutions qualify. The local rule skips ambiguous matches, reversions, lower-confidence
grammars and files over 64 KiB. For example, `f(1)` → `f(2` can become `f(2)`, but `f(new.value`
is ambiguous: the attribute could belong to the argument or the result. A successful repair
reports its route and location, not a passing type or behavior check.

If local repair abstains, hosted and larger local models get the original proposal with a
syntax advisory. Small and lean local tiers retain their refusal policy. Explicit
`allow_syntax_errors: true` bypasses repair and refusal. Exact artifact copies are never
rewritten, and AST rewrites retain their separate validation policy.

For coach fallback on blocking tiers, **also** set `edit.auto_repair.coach = true` and configure the
coach role. Only after the local rule abstains does the built-in coach receive one changed hunk,
its working version and file-relative parser positions. For separated changes,
Dial tries undoing each hunk in memory and proceeds only if exactly one undo restores parsing.
Ambiguous changes, exhausted isolation budgets and spans over 64 KiB skip the helper rather than
sending the whole file. The coach gets at most one attempt across the transaction. Its result
must preserve authored bytes and insert only one to four necessary syntax punctuation bytes,
not split a token or insert text inside a literal. Dial splices the replacement locally, reparses the
complete file and rechecks authorization before writing. An unsuccessful helper leaves the ordinary
syntax policy in charge. Blackbox recording stores bounded source in private state without promising
secret redaction; opt in deliberately.
Configured syntax blocking uses the same high-confidence error-count gate for native edits,
whole-file writes and AST rewrites, including staged AST token apply. The complete AST candidate
is checked before any sibling commits. Unsupported grammars remain nonblocking, existing error
counts may not increase, and `allow_syntax_errors: true` bypasses only this parser gate, not
approvals, witness checks or transaction freshness. Syntax success is not behavioral proof.
A syntax refusal states that nothing from the edit exists in the file and names identifiers it would
have introduced. Its retry advice scales with the change: a rewrite of most of a 40+ line file
points to `write`, a change of 40+ lines suggests smaller edits, and smaller changes are asked to
fix the text and retry.
While a provider streams edit arguments, Dial can display a **draft**, not a write. It samples
bounded proposals through the normal read-only edit planner only when the existing edit and read
policy permits it. Partial paths, unsupported formats, large edits and fast generations can skip
previews. The final call still goes through ordinary validation, approval and transaction checks.
Drafts are not model context, source observations or verification evidence.
Completed edit previews never execute tools or abort partial payloads; typed no-change results are
not failures. Previews without a current source-read grant are skipped rather than leaking diagnostics
or prompting for an implicit permission.

Notebook editors use a source projection with `# %% [code|markdown|raw] cell:N` markers,
not a lossy rewrite of notebook JSON. The rules for editing that projection are not in the `edit`
schema: they follow every ordinary `.ipynb` read and are appended to a failed notebook edit. Existing indexed cells retain their IDs and metadata;
changed code source clears stale execution output. Duplicate or nonexistent old indices are
rejected, while new unindexed cells receive new IDs. Dedicated cell reads accumulate only
genuinely returned Unicode ranges for the same fresh revision. Raw JSON inspection is separate
from projected-source evidence. Generic and dedicated writes share BOM/line-ending handling
and preserve arbitrary-precision JSON numbers.

## Tool reliability and measured interfaces

`memory.history` reports separate counts for tool errors, blocked or aborted calls (including skips), command/check failures and turn outcomes. Totals cover the scanned sessions before the result limit. Older tool errors without structured classification stay in the tool error count. A turn outcome such as `needs_input` is not a tool failure.

Local raster reads accept `photo.png` and `photo.png:img` in both `path` and `paths`. An existing literal filename wins. The suffix does not enable vision or change image limits.

`verify` keeps Node exception messages in plain and TAP output instead of Vite's generic `runnerError` metadata. A diagnostic alone does not establish a code failure.

Dial builds execution validation from the same tool-schema snapshot sent with each model request.
The system catalog is historical configuration; current schemas are authoritative. Current-call
names, valid argument examples and single-call restrictions appear in the offered definitions,
without inserting transient messages into the conversation or rewriting its cached prefix.
Investigation checkpoints still require real todos; tools withheld by a checkpoint are explained
as temporarily gated, and invalid todo calls receive a valid argument shape.

Tool definitions advertise only canonical names. Outside strict evaluation, Dial can repair an
unambiguous identifier spelling before validation: a tool name, a field of a closed record, or
a string enum value. This is not fuzzy execution: ambiguous matches and conflicting fields
are not resolved by guessing. Free-form text (including source code, commands and filenames)
is not spell-corrected. Normal scope, approval, sandbox and edit-witness requirements still apply.
The same local compatibility step handles built-in and extension tool arguments. For a field
declared `integer | null`, for example, it can turn `"3"` into `3` while preserving JSON `null`.
This also works for nullable numbers and booleans in nested records and lists. If the schema
also permits strings, the string stays a string. JSON-quoted field names are only unwrapped
in closed records, not in open maps where the quotes may be part of the user's data.
These conversions do not request another completion or retry a tool that has already run.

Tolerated argument forms, each equivalent to the canonical call: an object- or array-typed
field sent as a JSON string holding that container (`"repro": "{\"name\": …}"`) is decoded before
validation, while string-typed fields are never decoded; `verify` with `targets: []` is the
omitted selection. Local `glob` patterns and `grep` file filters may be absolute under a readable
workspace root. An absolute pattern stays anchored there: `/project/main.rs` matches only that
file, while the bare relative pattern `main.rs` also matches nested files. An explicit search
scope still narrows the results. File reads and witnessed edits accept either a project-relative
path or an authorized absolute path; changing the spelling grants no new access.

```sh
dial reliability status
dial reliability check
dial -m mlx/mlx-community/Qwen2.5-0.5B-Instruct-4bit reliability check --json
```

The explicit check makes up to eight model requests, each with a 60-second wall-clock limit, through the selected backend: read, grep,
glob, write, todo, edit, a fixture assertion through bash, and a two-call batch. Model output is
executed only after matching the exact expected tool and arguments, inside disposable fixtures.
It never edits project sources. The edit fixture uses the configured hashline or replace contract.
A profile that explicitly disables parallel calls skips the batch case rather than scoring it as
a model failure. Transport or fixture infrastructure failures preserve the previous profile rather than counting
as model failures. Local checks wait for idle compute, yield to foreground coding and obey stop
controls; Ctrl+C interrupts calls and compute waits. No training is required. Hosted checks use
the selected service and can incur its normal inference charges.

Results are private, model-scoped `reliability.json` records. Binding includes the selected backend,
model, model profile, edit format, server helper, available local path metadata and Hugging Face
main revision pointer. Results expire after seven days. This is metadata invalidation, not a full
hash of all weights; recheck after changing an external server's model behind an unchanged ID.
These fixtures measure tool contracts and operations, not overall coding accuracy. Automatic
interface selection excludes sessions with LoRA or steering because calibration currently tests
the base model. Failed fixture cases select one-call operation; two consecutive live contract
failures also select it for recovery. Invalid multi-call batches in this mode execute nothing.
Three consecutive contract-failure rounds stop by default. Normal runtime errors retain the
existing path/patch recovery, identical-call guards and stall limits.

Use `/reliability` during a turn to inspect successful calls, schema and runtime failures,
corrected rounds, check outcomes, time to the first useful action and the selected interface.
The panel reads a cached session snapshot; it performs no inference, Git or database work on the
render thread. **Settings → Improvement → Tool reliability** controls the gate, examples, automatic
interface selection and failed-round limit. CLI status shows saved base-model results, not another
session's live observations.

Local Chat Completions endpoints can [advertise strict tools](llm-transport.md#tool-calls-on-local-servers)
for automatic use when no profile is pinned. A pinned profile takes precedence.

For providers with documented strict tool support, explicitly declare the exact model profile:

```toml
[model_profiles.my_model.capabilities]
strict_tools = true
parallel_tool_calls = false
```

This extends an existing exact provider/model profile; do not infer support from a model's name.
Compatible object schemas receive native strict flags in Chat Completions, Responses and Anthropic
requests. Optional fields become nullable on the wire and their null placeholders are removed
before validating against the original execution schema. Required nulls, unknown properties and
invalid values remain errors. Unsupported schema compositions retain ordinary validation.
Dial-owned MLX does not use the `strict_tools` capability flag: its server applies the
schema-constrained tool-call decoder automatically for supported JSON-object tool templates (see
*Schema-constrained tool calls* in [improvement.md](improvement.md#fast-weight-candidates-without-long-training-runs)), so a strict declaration for that backend is rejected rather
than presented as a separate constraint. Runtime validation is always
active. Strict schemas constrain structure, not whether a path, edit or solution is correct.
See [OpenAI function calling](https://developers.openai.com/api/docs/guides/function-calling)
and [Anthropic strict tool use](https://platform.claude.com/docs/en/agents-and-tools/tool-use/strict-tool-use).

`finish completed` checks pending edits with existing focused verification before accepting the
claim. Open execution steps, blocked todos, unresolved failing checks, and outstanding background
jobs refuse completion on every model route; a final reply never closes a step. An edit whose
complete diff a tool result already showed does not trigger
a review; a file changed after its last shown diff, or by a non-edit tool, gets one bounded diff in
the refusal, and the next `finish completed` is accepted once that diff has been shown. A pending
diff or visual review continues the agent normally; it is not a tool failure or an accepted completion. Visual edits require fresh rendered
pixels in a subsequent model round. If inspection is unavailable, the agent reports that limit;
the visual reminder is bounded for each revision. Operator-declared behavioral checks and existing
bounded repair remain in force. `/reliability` distinguishes missing automatic checks from passing
checks; build or syntax success is not a certificate of task correctness. Inspect the diff and
use behavioral checks that cover the requested outcome.

## Resource edits and annotations

LSP workspace edits support ordered file create, rename, delete and text operations in one validated
transaction. Directory operations and confirmation-required annotations are refused before writes;
use the explicit directory workflow when needed. Revert refuses to overwrite external changes.
Refactoring snapshots skip common dependency/build directories (`node_modules`, `target`, `.venv`,
`venv`, and `__pycache__`) and continue past unreadable subdirectories. A server edit or resource
creation in an unobserved or incompletely scanned directory is refused, rather than assuming its
pre-request state. The snapshot is bounded to 100,000 entries; targets outside the captured set
are likewise refused. Valid same-position insertions are applied in server order.

`dial annotate artifact://HASH --note TEXT --start N --end N` stores bounded human feedback against
an immutable artifact hash and source range. `--list` returns a paginated annotation record.
`read` on `artifact://H:annotations` reads these records as source data; annotations never grant
execution authority or replace the artifact.
