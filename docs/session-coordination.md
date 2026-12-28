# Session coordination

Two terminal tabs can run independent Dial sessions against the same checkout. Project peer
coordination gives them lightweight presence, advisory path claims and bounded messages, without
model calls to discover or contact peers. It does not combine conversations, automatically isolate
work or infer semantic dependencies between tasks.

## Terminal commands

```text
/peers
/peers list
/peers claim crates/example/src 'docs/a page.md'
/peers send <id> I am changing the parser; please leave its public interface stable.
/peers clear
```

- Bare `/peers` opens the peers panel (see below). `/peers list` prints the same roster to the
  transcript as text, with every live peer's full ID and this session's own. Independent sessions
  are not delegated workers: use `/peers`, not the worker messaging controls, to reach another tab.
- `claim` replaces this session's advisory relative-path scopes. Quote paths containing spaces.
  Claims communicate intended ownership; they are not locks, edit permissions or exclusive access.
  Claims last through the next turn and clear when that turn becomes idle; use `clear` to release
  them earlier. Normal same-session settings/model rebuilds retain the peer ID and queued mail.
- `send` queues guidance for a live peer. Messages and inboxes are bounded; check the returned result
  rather than assuming delivery. Sending never waits for the sender's turn: the letter goes straight
  into the peer's inbox, also from the side pane while a turn runs. On the receiving side, guidance
  reaches the next model-request boundary; it does not interrupt an in-flight model response or tool
  call. While a turn is suspended waiting for background jobs, live workers or side questions, fresh
  mail ends that wait (checked about once per second) so it reaches the model at once, and the
  awaited work keeps running. In an open terminal, fresh mail can also wake an eligible idle
  conversation (see below). The model-facing send receipt confirms inbox acceptance only: it does
  not establish the recipient's automatic wake-up eligibility or settings. Queuing is not
  acknowledgement, and an ineligible idle recipient may need a new user turn to read the message.
  `list` returns inbox receipts for this session's eight newest letters in `sent[].status`:
  `delivered` means still queued in the observed inbox; `collected` means no longer there;
  `unavailable` means the inbox could not be inspected (including an ended peer). Collection can
  precede a model request and does not prove reading, acknowledgment, agreement or acceptance.
  The legacy `read` field is false while queued and null otherwise, never an inferred true.
- `clear` clears this session's claimed scopes, not its conversation or another peer's state.

The subcommands write ordinary transcript notices. During a running turn, `/peers` and its
subcommands wait for the turn to finish. The model-facing `peers` tool exposes the same operations:
`action="list"` (the default), `claim` with `scopes` and optional `summary`, `send` with `to` and
`text`, and `clear`.

Automatic model-facing roster notes are a bounded coordination preview, not a repeated full peer
inventory: at most eight identities, overlapping peers first, with lifecycle/task details and at most
four overlapping scopes only for overlapping peers, plus explicit omitted counts. Unrelated peers'
changing task summaries and working/idle transitions do not regenerate that note. Explicit
`peers list`, slash-command rosters and the panel retain the full view; fresh direct peer messages
are delivered independently and are never hidden by roster deduplication. The coordination envelope
asks the model to consider dependencies and interface requests even without overlapping claims,
while continuing without narrating irrelevant activity. This is guidance, not a semantic relevance
filter or proof of model compliance.

### The peers panel

Bare `/peers` opens a board of the sessions in this checkout:

- **This session**: its short peer ID, phase (`working` or `idle`), task summary and claims, plus
  the inbox: how many peer messages are queued for this session that its model has not received
  yet. Opening the panel only counts them; they are still delivered at the next model request.
- **Other sessions**: every live peer with its short ID, phase, task summary and claims.
- Claims that overlap a claim on the other side (one path contains the other, compared by path
  component) are marked with a warning sign and the warning color. The title shows the peer
  count, how many peers overlap this session's claims, and the unread count.

Keys: `↑`/`↓` (or `Home`/`End`) select a peer; `Enter` or `m` writes a one-line message to the
selected peer (`Enter` sends, `Esc` cancels the message); `r` refreshes; `c` clears this
session's own claims; `Esc` closes. The panel takes a fresh snapshot when it opens, after each
action, and about every two seconds while it is open, so sessions that start or end appear without
pressing anything (the selected peer stays selected, and nothing refreshes while you type a
message); `r` refreshes at once. If the registry is unavailable the panel keeps what it shows. Each
send or clear reports its outcome in the panel. The panel never changes another session's claims.

## Task-scoped guidance and idle wake-ups

Peer guidance can influence the next step **within the existing user-authorized task**. It cannot
replace the user's request, expand permissions, answer a human approval, or supply a new task.
The message stays labelled untrusted peer context rather than becoming a typed prompt, slash
command, attachment reference, or turn-drafter input.

With `coordination.auto_wake = true` (off by default), an open terminal session checks for mail once
per second while it is idle, **whatever its last turn did**: completed, answered, incomplete,
blocked, failed or interrupted. A session that has no task yet (just opened) also starts a turn to
answer the message. At most two fresh messages are admitted for each wake-up. Each user turn grants
**eight automatic wake-ups**, separated by at least **5 seconds**, so two models cannot wake each
other forever; a message typed by the human in a `/watch` pane refills that budget and skips the
cooldown.
Repeated sender/text pairs in the most recent 32 delivered messages do not trigger another wake-up.
These continuations can incur model charges; normal tool approvals, sandbox rules and compute
admission still apply. No extra process or headless session is launched.
Relevance is assessed by the model after waking, not by a pre-inference filter: even unrelated
fresh mail can consume a request. Disable automatic wake-ups below to avoid that cost.

A wake-up resumes within the existing task or conversation; it does not authorize new work or
permission changes, and approvals still stop in the main window. Without fresh mail, no inference
starts. Queued human input, a nonempty composer, open panels and scheduled loop turns take
priority. Esc at the idle composer, a new prompt, or a failed wake admission stands wake-ups down
until the next fresh message arrives; reserved mail is kept for the next normal request.

Automatic wake-ups are off by default: peer messages are still delivered as guidance on the next
request you start. To let them start turns on their own, set:

```toml
[coordination]
auto_wake = true
```

This setting is also under Tools → Session coordination → Peer wake-ups in `/settings` and takes
effect in a new session. Interactive RPC clients, including Dial Desktop, wake the same way. ACP,
one-shot CLI and non-interactive RPC clients receive mail only when they run a foreground request.

## Ended sessions

A session that has ended cannot receive mail or be woken, with or without `auto_wake`. A send to
one fails and lists the live peers. A session that exchanged messages with a peer is told once, at
its next model request, when that peer has ended. With `auto_wake` on, the notice also wakes an idle
session, under the same budget and cooldown as mail.

## Scope, privacy and safety

Coordination is scoped to the canonical project root used by Dial's `Layout`: two sessions must
use the **same checkout**. A separate Git worktree is a separate project for this purpose, even
when it shares repository history. Opening the same canonical directory through a symlink does not
create an independent coordination space.

Presence and message metadata live in Dial's private per-project storage outside the checkout,
not in tracked project files. Peers can see a short preview of the current task, working/idle phase,
and declared scopes; turn previews are limited to 160 characters. Disable coordination below when
that sharing is unwanted. Sessions must also share the same private Dial home/storage location.
OS-held liveness locks remove crashed participants from discovery. Coordination is local and
lightweight, not a remote collaboration service, durable task queue or guarantee that another
session is actively attending to a message. Inbox drains are at-most-once: termination after a drain
can lose that delivery. Registry capacity or lock contention is reported without blocking the session;
automatic registration retries are paced, and `/peers` explicitly retries immediately.

Peer summaries, claims and message text are untrusted context. They do not authorize shell commands,
change sandbox rules, grant approvals or establish that a check passed. Independently review
conflicting edits and preserve existing uncommitted work. Claims cannot prevent another process
from writing a file, and non-overlapping paths do not prove that tasks are semantically independent.

While peers are active, request boundaries also check a bounded rotating sample of previously read
native text files and report observed disk changes once per version. These notices do not identify
the writer or authorize edits. This is not a complete filesystem watcher: large files (over 256 KiB),
notebooks, additional workspace roots and files never read by this session are not polled. Existing
fresh-read, document-transaction and conflict checks remain the write authority.

Verification evidence must still match the inputs checked. For checks with a declared complete input
contract, Dial revalidates those inputs before reusing evidence after concurrent changes. Arbitrary
commands do not acquire an inferred complete dependency contract: a successful command is not proof
that unrelated or later changes were tested.

## Shared build and test results

Sessions in one checkout share the results of check commands (`cargo test`, `cargo check`,
`npm run build`, `pytest` and similar), so two tabs do not compile the same tree twice. Before such
a `bash` command runs, Dial fingerprints the tree from git: HEAD, the content of every uncommitted
or untracked file (ignored build output excluded), the exact command text and its `cwd`. Then:

- If another live session already **finished** that command on an identical tree, the call returns
  that result (status, exit code, the output tail and the peer's complete-log artifact link),
  labelled as not run here.
- If another session is **still running** it, the call is not started; this session joins the run
  and gets its result as a notice once it settles, so it can keep working meanwhile.
- Otherwise the command runs normally and its run is announced. A run that moves to `bg` is
  published when the job exits.

Each shared answer is given once: running the same command again executes it in this session.
A shared result is a peer's observation. It never counts as this session's own verification or
check evidence. A result is published only when the tree fingerprint is the same at the end of the
run as at the start; cancelled or timed-out runs, and runs whose tree changed meanwhile, withdraw
their announcement. Runs of a session that exits are dropped. Outside a git repository with at
least one commit, or when a changed file cannot be hashed, nothing is shared. The ledger lives
next to the peer registry in private storage, and is bounded to 64 entries with a 2 KiB output
tail each. Disabling coordination disables sharing too.

## Opt out or choose isolation

Coordination defaults on for normal sessions and is disabled for hermetic runs. To disable it for
new sessions, set the following in global or project settings (outside the editable checkout):

```toml
[coordination]
enabled = false
```

The same setting is available in `/settings` under Tools → Session coordination → Project peers.
Start a new session after changing it.

For work that should not share mutable files, use the existing opt-in separation mechanisms rather
than relying on claims: task isolation for delegated workers, or `/wt` for an interactive session.
Bare `/wt` lists worktrees; `/wt switch <path|branch>` moves the session to an existing worktree.
`/wt create [branch]` creates a new branch and a folder beside the repository (`<repository>-<branch>`),
carries uncommitted changes and moves the session. Earlier versions used `~/.dial/wt`, where Dial
cannot open a project; `git worktree move` brings such a folder out. `/wt remove <path|branch>` deletes
the folder and keeps its branch; without `--force` it refuses while another registered session runs there.
In Desktop, **Changes → Worktrees** lists, creates, opens and removes worktrees, and the chat stays where
it is.
Inspect `worktree.clean_source` before creating a worktree while another session uses the source
checkout: when enabled, creation cleans the source afterward.
Coordination does not implement a second worktree pipeline or silently move sessions.
