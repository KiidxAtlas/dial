//! The catalog session (`--preview=demo`, `?state=demo`): every kind of row, outcome and card the
//! transcript can draw, fed through the same reducer as live events. It is a reference sheet for
//! targeted UI changes, not a plausible conversation. Add an example here with each new row kind;
//! `tests.rs` checks that no activity or outcome is missing.

use crate::model::Model;
use dial_client::{Event, Message};
use serde_json::{Value, json};

struct Demo<'a> {
    model: &'a mut Model,
    workspace: &'a str,
    next: usize,
}

impl Demo<'_> {
    fn event(&mut self, body: Value) {
        let kind = body["event"].as_str().unwrap_or_default().to_owned();
        self.model
            .apply(crate::engine::Update::Message(Message::Event(Event {
                kind,
                body,
            })));
    }

    fn user(&mut self, text: &str, images: usize) {
        self.model.conversation.push_user(text, images);
    }

    fn text(&mut self, delta: &str) {
        self.event(json!({"event": "text", "delta": delta}));
    }

    fn reasoning(&mut self, delta: &str) {
        self.event(json!({"event": "reasoning", "delta": delta}));
    }

    /// The end of one model response: calls made before it share a batch.
    fn respond(&mut self) {
        self.event(json!({"event": "inference_done"}));
    }

    fn notice(&mut self, kind: &str, lane: &str, message: &str) {
        self.event(json!({"event": "notice", "kind": kind, "lane": lane, "message": message}));
    }

    /// Start a call and return its id; it runs until [`Self::result`].
    fn start(&mut self, name: &str, label: &str, target: &str, args: Value) -> String {
        self.next += 1;
        let id = format!("d{}", self.next);
        self.event(
            json!({"event": "tool_arguments", "index": 0, "id": id, "name": name,
            "delta": args.to_string()}),
        );
        self.event(json!({"event": "tool_call", "call_id": id, "name": name, "summary": target}));
        let tone = match name {
            "bash" | "bg" => "shell",
            "edit" | "write" => "edit",
            "agent" => "workers",
            _ => "tools",
        };
        self.event(
            json!({"event": "tool_card", "call_id": id, "label": label, "target": target,
            "tone": tone}),
        );
        id
    }

    fn result(&mut self, id: &str, mut result: Value) {
        result["event"] = json!("tool_result");
        result["call_id"] = json!(id);
        self.event(result);
    }

    fn call(&mut self, name: &str, label: &str, target: &str, args: Value, result: Value) {
        let id = self.start(name, label, target, args);
        self.result(&id, result);
    }

    fn path(&self, relative: &str) -> String {
        format!("{}/{relative}", self.workspace)
    }

    /// The receipt the end-of-turn review is drawn from.
    fn turn_files(&mut self, file_changes: Value, changeset: Value) {
        self.event(json!({"event": "turn_files", "file_changes": file_changes,
            "changeset": changeset}));
    }
}

fn ok(text: &str) -> Value {
    json!({"text": text, "is_error": false, "status": "ok"})
}

fn failed(status: &str, text: &str) -> Value {
    json!({"text": text, "is_error": true, "status": status})
}

/// A shell result with the process facts that decide its outcome.
fn exited(code: i64, text: &str) -> Value {
    let mut result = if code == 0 {
        ok(text)
    } else {
        failed("error", text)
    };
    result["process"] = json!({"started": true, "exit_code": code});
    result
}

fn verified(ok_: bool, rows: Value, text: &str) -> Value {
    let mut result = if ok_ { ok(text) } else { failed("error", text) };
    result["data"] = json!({"results": rows});
    result
}

pub(super) fn fill(model: &mut Model, workspace: &str) {
    let mut demo = Demo {
        model,
        workspace,
        next: 0,
    };
    exploring_and_editing(&mut demo);
    outcomes_and_messages(&mut demo);
    answers_and_cards(&mut demo);
    still_running(&mut demo);
}

/// Turn 1: batched calls, diffs, images, speech, passing and failing checks, then its review.
fn exploring_and_editing(d: &mut Demo<'_>) {
    d.user("Demo 1: explore, edit, check and review.", 1);
    d.notice(
        "omni",
        "divider",
        "Omni · Strategy: investigate before editing",
    );
    d.reasoning("Requests enter through the router, so a middleware layer is the least invasive place. I should look for a clock abstraction first so the tests stay deterministic.");
    d.text("Three independent lookups first, sent as **one batch**.");
    d.call(
        "read",
        "Read",
        "src/server/router.rs",
        json!({"path": "src/server/router.rs"}),
        ok("1:pub struct Router {\n2:    chain: Vec<Layer>,\n3:}"),
    );
    d.call(
        "search",
        "Search",
        "\"Instant::now\" in src/",
        json!({"action": "text", "pattern": "Instant::now"}),
        ok("src/util/clock.rs:4: pub trait Clock"),
    );
    d.call(
        "read",
        "Inspect",
        "tokio::time",
        json!({"action": "dependency", "path": "tokio"}),
        ok("tokio 1.40 · time/instant.rs"),
    );
    d.respond();
    d.text("I’ll check the HTTP specifications before changing the middleware.");
    d.respond();
    let mut status = ok("RFC 6585 §4: 429 Too Many Requests");
    status["data"] = json!({"provider":"exa","intent":"docs","cached":false,"results":[
        {"title":"RFC 6585 · Additional HTTP Status Codes","url":"https://www.rfc-editor.org/rfc/rfc6585","snippet":"The 429 status code indicates that the user has sent too many requests in a given amount of time."},
        {"title":"429 Too Many Requests","url":"https://developer.mozilla.org/en-US/docs/Web/HTTP/Reference/Status/429","snippet":"A Retry-After header may be included to indicate how long a client should wait."}
    ]});
    d.call(
        "web_search",
        "Web search",
        "token bucket Retry-After",
        json!({"query": "token bucket Retry-After"}),
        status,
    );
    let mut timing = ok("Retry-After accepts a date or a delay in seconds.");
    timing["data"] = json!({"provider":"exa","intent":"docs","cached":true,"results":[
        {"title":"RFC 9110 · HTTP Semantics","url":"https://www.rfc-editor.org/rfc/rfc9110#section-10.2.3","snippet":"The value of this field can be either an HTTP-date or a number of seconds to delay after receiving the response."}
    ]});
    d.call(
        "web_search",
        "Web search",
        "Retry-After delay seconds",
        json!({"query":"Retry-After delay seconds", "intent":"docs", "cache":true}),
        timing,
    );
    d.respond();
    d.text("Use **429 Too Many Requests** when a client exceeds its limit. [RFC 6585](https://www.rfc-editor.org/rfc/rfc6585) allows a Retry-After header.");
    d.respond();
    d.call(
        "web_fetch",
        "Fetch",
        "https://www.rfc-editor.org/rfc/rfc6585",
        json!({"url": "https://www.rfc-editor.org/rfc/rfc6585"}),
        ok("The 429 status code indicates …"),
    );
    d.call(
        "todo",
        "Plan",
        "4 steps",
        json!({"tasks": []}),
        ok("Plan saved"),
    );
    d.respond();
    d.event(json!({"event": "todo", "tasks": [
        {"content": "Trace request routing", "status": "completed"},
        {"content": "Add the limiter middleware", "status": "completed"},
        {"content": "Cover limits with tests", "status": "in_progress"},
        {"content": "Document the settings", "status": "pending"}
    ]}));

    d.text("Now the edits. Each one shows its diff.");
    let mut edit = ok(
        "updated (+2 -1 lines)\nchange preview (+2 -1 lines)\n@@ -10,3 +10,4 @@\n     let chain = vec![\n-        auth(),\n+        limiter(rate),\n+        auth(),\n     ];",
    );
    edit["changed_paths"] = json!([d.path("src/server/router.rs")]);
    d.call(
        "edit",
        "Edit",
        "src/server/router.rs",
        json!({"action": "modify", "input": "[src/server/router.rs]"}),
        edit,
    );
    let mut write = ok(
        "created\nchange preview (+3 -0 lines)\n@@ -0,0 +1,3 @@\n+pub struct Limiter {\n+    rate: Rate,\n+}",
    );
    write["changed_paths"] = json!([d.path("src/server/limiter.rs")]);
    d.call(
        "write",
        "Write",
        "src/server/limiter.rs",
        json!({"path": "src/server/limiter.rs", "content": "pub struct Limiter {}"}),
        write,
    );
    let icon = "src-tauri/icons/128x128@2x.png";
    let mut image = ok(&format!("Wrote {icon} (256x256)"));
    image["changed_paths"] = json!([d.path(icon)]);
    d.call(
        "image_gen",
        "Generate image",
        icon,
        json!({"prompt": "app icon"}),
        image,
    );
    d.respond();

    d.call(
        "bash",
        "Run",
        "cargo build -p server",
        json!({"command": "cargo build -p server"}),
        exited(
            101,
            "error[E0599]: no method named `retry_after` found for struct `Bucket`\n  --> src/server/limiter.rs:42:18",
        ),
    );
    d.respond();
    d.call(
        "bash",
        "Run",
        "cargo build -p server",
        json!({"command": "cargo build -p server"}),
        exited(0, "Finished `dev` profile in 4.1s"),
    );
    d.call(
        "bash",
        "Check",
        "cargo test -p server limiter",
        json!({"command": "cargo test -p server limiter", "check": true}),
        exited(
            101,
            "running 3 tests\ntest limiter::allows_burst ... ok\ntest limiter::refills ... FAILED\ntest result: FAILED. 2 passed; 1 failed\n\nfailures:\n    limiter::refills",
        ),
    );
    d.call(
        "bash",
        "Check",
        "cargo fmt --check",
        json!({"command": "cargo fmt --check", "check": true}),
        exited(0, ""),
    );
    d.respond();
    d.call(
        "verify",
        "Verify",
        "plan",
        json!({"plan": true}),
        ok("fmt, test: would run"),
    );
    d.call(
        "verify",
        "Verify",
        "fmt, lint",
        json!({"targets": ["fmt", "lint"]}),
        verified(
            true,
            json!([{"command": "cargo fmt --check", "status": "passed", "ran": true},
                {"command": "cargo clippy", "status": "passed", "ran": true}]),
            "2 checks passed",
        ),
    );
    d.call(
        "verify",
        "Verify",
        "fmt",
        json!({"targets": ["fmt"]}),
        verified(
            true,
            json!([{"command": "cargo fmt --check", "status": "passed", "ran": false, "reused": true}]),
            "Reused: inputs unchanged",
        ),
    );
    d.call(
        "verify",
        "Verify",
        "docs",
        json!({"targets": ["docs"]}),
        verified(
            false,
            json!([{"command": "make docs", "status": "unverified", "ran": true}]),
            "Unverified: inputs changed while the check ran",
        ),
    );
    d.respond();
    d.event(
        json!({"event": "tool_arguments", "index": 0, "id": "d-speech", "name": "speech",
        "delta": json!({"action": "speak", "text": "The limiter is in; one test still fails."}).to_string()}),
    );
    d.result("d-speech", ok("Speech played successfully."));
    d.respond();
    d.text("The limiter is in place, but `limiter::refills` still fails. The review below lists files, line counts and every check.");
    d.turn_files(
        json!({"paths": ["src/server/router.rs", "src/server/limiter.rs", icon], "incomplete": null,
            "lineCounts": [{"path": "src/server/router.rs", "added": 2, "removed": 1},
                {"path": "src/server/limiter.rs", "added": 3, "removed": 0},
                {"path": icon, "binary": true}]}),
        json!({
            "checkpoint_turn": 1, "outcome": "completed",
            "groups": [{"id": "limiter", "label": "Rate limiter", "intent": "Limit requests",
                "contract_rules": ["server-tests"],
                "files": [{"path": "src/server/router.rs", "writers": ["main"]},
                    {"path": "src/server/limiter.rs", "writers": ["main", "reviewer"], "overlap": "Also written by a worker"}]}],
            "checks": [
                {"name": "limiter tests", "command": "cargo test -p server limiter", "status": "code_failed",
                    "proof_state": "regression", "baseline_status": "passed", "required_by_contract": ["server-tests"], "ran": true, "current": true},
                {"name": "integration", "command": "cargo test --test api", "status": "code_failed",
                    "proof_state": "new_failure", "ran": true, "current": true},
                {"name": "lint", "command": "cargo clippy", "status": "code_failed",
                    "proof_state": "pre_existing_failure", "baseline_status": "code_failed", "ran": true, "current": true},
                {"name": "docs", "command": "make docs", "status": "passed", "proof_state": "stale", "ran": true, "current": false},
                {"name": "windows", "command": "make test-windows", "status": "unverified", "proof_state": "not_run", "ran": false, "current": false},
                {"name": "format", "command": "cargo fmt --check", "status": "passed", "proof_state": "passed", "ran": true, "current": true}],
            "summary": {"files_changed": 3, "checks_passed": 1, "checks_failed": 3, "regressions": 1,
                "pre_existing_failures": 1, "checks_stale": 1, "checks_not_run": 1},
            "contract": {"active": true, "block_regressions": true, "triggered_rules": ["server-tests"],
                "missing_required_checks": []},
            "uncheckpointed_shell_commands": 1, "uncheckpointed_extension_calls": 0
        }),
    );
}

/// Turn 2: every way a call can end short of success, plus notices and received messages.
fn outcomes_and_messages(d: &mut Demo<'_>) {
    d.user(
        "Demo 2: tool errors, stopped calls, notices and messages.",
        0,
    );
    let run = json!({"command": "make deploy"});
    d.call(
        "read",
        "Read",
        "src/missing.rs",
        json!({"path": "src/missing.rs"}),
        failed("error", "No such file or directory"),
    );
    d.call(
        "bash",
        "Run",
        "git push --force",
        json!({"command": "git push --force"}),
        failed("blocked", "Blocked by a deny rule"),
    );
    d.call(
        "bash",
        "Run",
        "make deploy",
        run.clone(),
        failed("skipped", "Skipped: an earlier call in the batch failed"),
    );
    d.call(
        "bash",
        "Run",
        "sleep 600",
        json!({"command": "sleep 600"}),
        failed("timeout", "Timed out after 120 s"),
    );
    d.call(
        "bash",
        "Run",
        "make soak",
        json!({"command": "make soak"}),
        failed("aborted", "Aborted by the user"),
    );
    let mut cancelled = failed("error", "Cancelled");
    cancelled["process"] = json!({"started": true, "cancelled": true});
    d.call("bash", "Run", "make deploy", run, cancelled);
    let mut expected = ok("(no matches)");
    expected["process"] = json!({"started": true, "exit_code": 1});
    expected["data"] = json!({"expected_exit_codes": [0, 1]});
    d.call(
        "bash",
        "Run",
        "grep -q TODO src",
        json!({"command": "grep -q TODO src"}),
        expected,
    );
    d.respond();
    let mut invalid = failed("error", "missing required argument `path`");
    invalid["data"] = json!({"call_form": {"kind": "schema", "executed": false}});
    d.call("read", "Read", "", json!({}), invalid);
    let mut unsupported = failed("error", "eval does not support `language: ruby`");
    unsupported["data"] = json!({"error_kind": "unsupported_operation"});
    d.call(
        "eval",
        "Eval",
        "ruby",
        json!({"language": "ruby", "code": "1"}),
        unsupported,
    );
    let mut unavailable = failed("error", "The search provider is unavailable");
    unavailable["data"] = json!({"error_kind": "provider_unavailable"});
    d.call(
        "web_search",
        "Web search",
        "release notes",
        json!({"query": "release notes"}),
        unavailable,
    );
    let unknown = d.start(
        "bash",
        "Run",
        "./migrate.sh",
        json!({"command": "./migrate.sh"}),
    );
    d.event(json!({"event": "replay_message", "message":
        {"role": "tool", "tool_call_id": unknown, "content": "migrating…"}}));
    d.respond();

    d.call(
        "agent",
        "Delegate",
        "review the limiter",
        json!({"action": "start", "task": "review the limiter"}),
        ok("task-1 started"),
    );
    d.call(
        "bg",
        "Wait for",
        "bg1 · cargo test",
        json!({"action": "wait", "name": "bg1"}),
        ok("bg1 exited 0"),
    );
    d.call(
        "ask",
        "Ask",
        "Which remote?",
        json!({"action": "questions"}),
        ok("origin"),
    );
    d.respond();
    d.event(
        json!({"event": "replay_message", "message": {"role": "user",
        "content": "Review finished: the refill rounding drops partial tokens.",
        "dial_worker_result": "reviewer"}}),
    );
    d.event(
        json!({"event": "notice", "message": "Project peer 4f1a sent a coordination message."}),
    );

    d.notice(
        "steering",
        "context",
        "Steering applied to the running turn",
    );
    // Every shape of decision-model activity (`omni_activity` in the engine).
    for decision in [
        "Strategy: none",
        "Strategy: unavailable",
        "Online · Routing: suggested separate work",
        "Rule checks: 2 matched · 1 cleared",
        "Thinking effort: high",
        "Offline · check llama.cpp and run `dial omni install`, then retry",
    ] {
        d.notice("omni", "divider", &format!("Omni · {decision}"));
    }
    d.event(json!({"event": "notice", "kind": "steer", "message": "Also keep the old config key working."}));
    d.notice("skill", "context", "Loaded skill rust-best-practices");
    d.notice("tools", "context", "Enabled tools: browser, computer");
    d.notice("plan", "context", "Plan mode off");
    d.notice(
        "coach",
        "context",
        "Coach (unverified): add a test for the burst boundary",
    );
    d.notice("hook", "context", "Hook post_edit: formatted 1 file");
    d.notice(
        "verification",
        "context",
        "Running configured checks: fmt, test",
    );
    d.notice(
        "model",
        "context",
        "Switched to Claude Opus 4.1 after the primary failed",
    );
    d.notice(
        "subagent",
        "context",
        "task-1 finished: 1 finding, unverified",
    );
    d.notice(
        "learning",
        "context",
        "Saved a recipe: run limiter tests with the fake clock",
    );
    d.notice(
        "continue",
        "context",
        "Continuing: 1 plan step is unfinished",
    );
    d.notice("wait", "context", "Waiting for bg1");
    d.notice(
        "recovery",
        "alert",
        "Repeated identical call stopped; try a different approach",
    );
    d.notice(
        "compaction",
        "divider",
        "Context compacted · 42k tokens freed",
    );

    d.text("This partial answer is discarded by a provider retry and stays visible as abandoned.");
    d.notice("retry", "context", "Provider error 529; retrying");
    d.text("And this is the answer from the next attempt.");
    d.turn_files(
        json!({"paths": [], "incomplete": "A shell command changed files outside tracking", "lineCounts": []}),
        Value::Null,
    );
    d.notice("interrupted", "alert", "Turn interrupted");
    d.event(json!({"event": "fatal", "message": "The provider returned 401: check your API key."}));
}

/// Turn 3: Markdown, diagrams, every interactive card and a move proposal. The proposal ends this
/// answer because Desktop offers it only under the newest one, once no turn is running
/// (`&settled` in the browser preview).
fn answers_and_cards(d: &mut Demo<'_>) {
    d.user("Demo 3: Markdown, diagrams and interactive cards.", 0);
    d.reasoning("Show one of everything the answer renderer can draw.");
    d.text(MARKDOWN);
}

const MARKDOWN: &str = r####"## Markdown

Text with **bold**, _italic_, `inline code`, a [link](https://example.com) and a file, `src-tauri/icons/128x128@2x.png`.

> A block quote.

- [x] a finished item
- [ ] an open item

| Limit | Burst | Status |
|---|---:|---|
| anonymous | 10 | on |
| signed in | 100 | on |

```rust
pub fn retry_after(&self) -> Duration {
    self.next_refill - self.clock.now()
}
```

![App icon](src-tauri/icons/128x128@2x.png)

### Diagrams

```mermaid
flowchart LR
  A[Request] --> B{Tokens left?}
  B -->|yes| C[Handler]
  B -->|no| D[429]
```

```mermaid
sequenceDiagram
  Client->>Limiter: GET /items
  Limiter-->>Client: 429 Retry-After
```

```mermaid
stateDiagram-v2
  [*] --> Full
  Full --> Empty: burst
  Empty --> Full: refill
```

```mermaid
xychart-beta
  title "Requests per second"
  x-axis [a, b, c]
  y-axis "rps" 0 --> 100
  bar [30, 80, 55]
```

### Cards

```dial-app
{"title":"Guide card","kind":"guide","steps":[{"title":"Install","text":"Run the installer.","checklist":["Rust installed"]},{"title":"Configure","text":"Set `rate_limit`."}],"followUps":[{"label":"Go deeper","ask":"Explain the limiter settings"}]}
```

```dial-app
{"title":"Calculator card","kind":"calculator","inputs":[{"id":"rps","label":"Requests per second","type":"slider","min":0,"max":100,"step":5,"value":20},{"id":"on","label":"Burst","type":"toggle","value":1}],"outputs":[{"id":"minute","label":"Per minute","formula":"rps * 60 * (on ? 2 : 1)","decimals":0}]}
```

```dial-app
{"title":"Compare card","kind":"compare","tabs":[{"label":"Token bucket","text":"Allows bursts."},{"label":"Fixed window","text":"Simpler, spiky at edges."}]}
```

```dial-app
{"title":"Explore card","kind":"explore","diagram":"flowchart LR\n  A[Client] --> B[Server]","intro":"Select a node.","nodes":{"A":{"text":"Sends requests."},"B":{"text":"Applies the limit."}}}
```

```dial-app
{"title":"Screens card","kind":"screens","screens":[{"id":"start","text":"Is the client signed in?","choices":[{"label":"Yes","to":"end"}]},{"id":"end","text":"Burst limit is 100."}]}
```

```dial-app
{"title":"Surface card","kind":"surface","version":1,"layout":"grid","blocks":[{"title":"Context","kind":"markdown","text":"Two blocks side by side."},{"title":"Choices","kind":"compare","tabs":[{"label":"A","text":"First"},{"label":"B","text":"Second"}]}]}
```

```dial-app
{"title":"Demo card","kind":"demo","html":"<button onclick=\"this.textContent='Clicked'\">Try it</button>"}
```

```dial-move-chat
{"path":"/Users/demo/code/another-project"}
```"####;

/// Turn 4: the live states: a draft edit, a running test with progress, a question and approval.
fn still_running(d: &mut Demo<'_>) {
    d.user("Demo 4: a turn that is still running.", 0);
    // A draft preview exists only while the arguments stream, before the `tool_call`.
    d.event(
        json!({"event": "tool_arguments", "index": 0, "id": "d-draft", "name": "edit",
        "delta": "{\"action\":\"modify\""}),
    );
    d.event(json!({"event": "edit_preview", "id": "d-draft",
        "text": "@@ -4,2 +4,3 @@\n struct Limiter {\n+    burst: u32,\n }"}));
    let test = d.start(
        "bash",
        "Check",
        "cargo test -p server",
        json!({"command": "cargo test -p server", "check": true}),
    );
    d.event(json!({"event": "tool_output", "call_id": test, "name": "bash",
        "delta": "running 12 tests\ntest limiter::allows_burst ... ok\ntest limiter::refills ... FAILED\n"}));
    d.event(
        json!({"event": "tool_progress", "call_id": test, "name": "bash",
        "text": "7 of 12 tests passed, 1 failed"}),
    );
    d.event(json!({"event": "approval", "approval_id": "demo-approval", "tool": "bash",
        "summary": "git push -u origin feature/rate-limit",
        "approval_preview": {"session": "This command in this session.", "project": null, "unavailableReason": null}}));
    d.event(json!({"event": "question", "presentation_ack_required": true, "request": {
        "question_id": "demo-question", "generation": 1, "session_id": super::SESSION,
        "timeout_seconds": 0, "notify": true,
        "questions": [{"id": "remote", "header": "Push", "question": "Which remote should the branch go to?",
            "options": [{"label": "origin", "description": "your fork"}, {"label": "upstream"}], "recommended": 0}]
    }}));
}
