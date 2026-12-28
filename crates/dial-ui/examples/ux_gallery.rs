//! Render the real terminal components to a local HTML review sheet, without providers or secrets.
//! cargo run -p dial-ui --example ux_gallery -- before
//! Output: $TMPDIR/dial-ux-review/before.html (use `after` for a separate comparison).
use dial_agent::agent::workflow::questions::{Question, QuestionOption, QuestionRequest};
use dial_agent::agent::workflow::todo::TodoList;
use dial_llm::{
    config::settings_store::Scope,
    llm::{
        catalog::{Discovery, ModelEntry, ProviderStatus},
        model_config::{BusySend, ModelSelection, RoleSource, RoleStatus, UiConfig},
    },
};
use dial_storage::storage::session::{SearchHit, SessionInfo};
use dial_ui::ui::{
    Rows,
    composer::{CommandEntry, CommandKind, Composer, ComposerCtx, SteerStage},
    keys::Keymap,
    overlay::{
        DrawCtx,
        history_search::HistorySearchOverlay,
        jobs::{JobRow, JobsOverlay},
        models::ModelOverlay,
        palette::{PaletteEntry, PaletteOverlay},
        providers::ProviderOverlay,
        settings::SettingsOverlay,
        shortcuts::ShortcutOverlay,
        subagents::SubagentsOverlay,
    },
    questions::Dialog,
    session_picker::Picker,
    status::{Phase, StatusData},
    subagent_model::{AgentEntry, AgentStatus, HubSnapshot, Totals},
    theme::{Glyphs, Theme},
    transcript::{Transcript, TranscriptCtx},
    welcome::{self, View, WelcomeInfo},
    work_panel::{self, Facts, Tab},
    worker_pins::WorkerBoard,
};
use ratatui::{
    Terminal,
    backend::TestBackend,
    buffer::Buffer,
    style::{Color, Modifier},
    widgets::Paragraph,
};
use std::{fmt::Write as _, fs, sync::Mutex};

/// Plain-text copy of every screen, written next to the HTML so reviews can diff before/after.
static TEXT: Mutex<String> = Mutex::new(String::new());
use unicode_width::UnicodeWidthStr;

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}
fn color(c: Color) -> String {
    match c {
        Color::Reset => "inherit".into(),
        Color::Rgb(r, g, b) => format!("#{r:02x}{g:02x}{b:02x}"),
        Color::Indexed(n) if n >= 232 => {
            let v = 8 + (n - 232) as u16 * 10;
            format!("rgb({v},{v},{v})")
        }
        Color::Indexed(n) if n >= 16 => {
            let n = n - 16;
            let v = |x: u8| if x == 0 { 0 } else { 55 + x as u16 * 40 };
            format!("rgb({},{},{})", v(n / 36), v(n / 6 % 6), v(n % 6))
        }
        other => {
            let n = match other {
                Color::Black => 0,
                Color::Red => 1,
                Color::Green => 2,
                Color::Yellow => 3,
                Color::Blue => 4,
                Color::Magenta => 5,
                Color::Cyan => 6,
                Color::Gray => 7,
                Color::DarkGray => 8,
                Color::LightRed => 9,
                Color::LightGreen => 10,
                Color::LightYellow => 11,
                Color::LightBlue => 12,
                Color::LightMagenta => 13,
                Color::LightCyan => 14,
                Color::White => 15,
                Color::Indexed(n) => n as usize,
                _ => 7,
            };
            [
                "#15171e", "#e06c75", "#98c379", "#e5c07b", "#61afef", "#c678dd", "#56b6c2",
                "#abb2bf", "#626875", "#ff7a85", "#b1df90", "#ffda94", "#85c7ff", "#e1a0ff",
                "#86e5eb", "#f1f3f5",
            ][n]
                .into()
        }
    }
}
fn screen(out: &mut String, title: &str, buffer: &Buffer, light: bool) {
    write!(
        out,
        "<h2>{}</h2><div class=screen style=\"background:{};color:{}\">",
        escape(title),
        if light { "#fafafa" } else { "#111318" },
        if light { "#202531" } else { "#e0e3ea" }
    )
    .unwrap();
    let mut text = format!("=== {title}\n");
    for y in 0..buffer.area.height {
        let row: String = (0..buffer.area.width)
            .map(|x| buffer[(x, y)].symbol())
            .collect();
        let _ = writeln!(text, "{}", row.trim_end());
    }
    TEXT.lock().unwrap().push_str(&text);
    for y in 0..buffer.area.height {
        out.push_str("<div class=row>");
        let mut x = 0;
        while x < buffer.area.width {
            let c = &buffer[(x, y)];
            let mut symbols = String::new();
            let mut next = x;
            // Coalesce adjacent cells with identical presentation. One span per cell made
            // the review sheet needlessly huge; runs preserve the exact column widths.
            while next < buffer.area.width {
                let cell = &buffer[(next, y)];
                if cell.fg != c.fg || cell.bg != c.bg || cell.modifier != c.modifier {
                    break;
                }
                symbols.push_str(cell.symbol());
                next += cell
                    .symbol()
                    .width()
                    .max(1)
                    .min((buffer.area.width - next) as usize) as u16;
            }
            let width = next - x;
            let reverse = c.modifier.contains(Modifier::REVERSED);
            let (fg, bg) = if reverse { (c.bg, c.fg) } else { (c.fg, c.bg) };
            write!(out,"<span style=\"display:inline-block;width:{width}ch;color:{};background:{};font-weight:{};opacity:{};text-decoration:{}\">{}</span>", color(fg), if bg == Color::Reset {"transparent".into()} else {color(bg)}, if c.modifier.contains(Modifier::BOLD) {700} else {400}, if c.modifier.contains(Modifier::DIM) {"0.65"} else {"1"}, if c.modifier.contains(Modifier::CROSSED_OUT) {"line-through"} else if c.modifier.contains(Modifier::UNDERLINED) {"underline"} else {"none"}, escape(&symbols)).unwrap();
            x = next;
        }
        out.push_str("</div>");
    }
    out.push_str("</div>");
}
fn rows_buffer(rows: Rows, width: u16, height: u16) -> Buffer {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal
        .draw(|f| f.render_widget(Paragraph::new(rows), f.area()))
        .unwrap();
    terminal.backend().buffer().clone()
}
fn main() -> anyhow::Result<()> {
    let label = std::env::args().nth(1).unwrap_or_else(|| "after".into());
    anyhow::ensure!(
        matches!(label.as_str(), "before" | "after"),
        "use before or after"
    );
    let mut out = String::from(
        "<!doctype html><meta charset=utf-8><title>Dial terminal UX review</title><style>body{margin:32px;background:#20232b;color:#e0e3ea;font:14px system-ui}h1{font-size:24px}h2{font-size:14px;margin:28px 0 8px;color:#b8c2d9}.screen{display:table;padding:20px;border:1px solid #434956;border-radius:12px;box-shadow:0 10px 24px #0004}.row{font:14px/21px ui-monospace,Menlo,monospace;white-space:pre;height:21px}p{max-width:850px;line-height:1.5}a{color:#a9ccff}</style>",
    );
    write!(
        out,
        "<h1>Dial · {label} · terminal component review</h1><p>Actual ratatui test-backend cells, not a redesigned web interface. Synthetic fixture data; no provider requests. Browser fonts approximate a terminal. <a href=before.html>Before</a> · <a href=after.html>After</a></p>"
    )?;
    let keys = Keymap::defaults();
    let ui = UiConfig::default();
    for (width, height, theme, light, name) in [
        (
            120,
            40,
            Theme::builtin("dial-dark").unwrap(),
            false,
            "Tall · 120 × 40",
        ),
        (
            200,
            40,
            Theme::builtin("dial-dark").unwrap(),
            false,
            "Wide · 200 × 40",
        ),
        (
            100,
            24,
            Theme::builtin("dial-dark").unwrap(),
            false,
            "Dark · 100 × 24",
        ),
        (
            60,
            20,
            Theme::builtin("dial-dark").unwrap(),
            false,
            "Compact · 60 × 20",
        ),
        (
            38,
            16,
            Theme::builtin("dial-dark")
                .unwrap()
                .with_glyphs(Glyphs::Ascii),
            false,
            "ASCII · 38 × 16",
        ),
        (
            100,
            24,
            Theme::builtin("dial").unwrap(),
            true,
            "Light · 100 × 24",
        ),
    ] {
        let info = WelcomeInfo {
            version: "0.1.10".into(),
            provider: "local".into(),
            model: "qwen3.5-9b".into(),
            project: "~/projects/atlas".into(),
            branch: "main".into(),
            approval: "write".into(),
            approval_meaning: dial_llm::config::types::Approval::Write
                .description()
                .into(),
            sandbox: "dev".into(),
            submit_key: keys.label(dial_ui::ui::keys::Action::Submit),
            dismiss_key: keys.label(dial_ui::ui::keys::Action::Dismiss),
            tips: vec![
                (
                    keys.label(dial_ui::ui::keys::Action::CommandPalette),
                    "actions".into(),
                ),
                ("/".into(), "commands".into()),
            ],
            setup_hint: "/model to choose one".into(),
            ..Default::default()
        };
        let mut status = StatusData {
            provider: info.provider.clone(),
            model: info.model.clone(),
            project_path: info.project.clone(),
            branch: info.branch.clone(),
            approval: info.approval.clone(),
            sandbox: info.sandbox.clone(),
            context_window: 32768,
            ..Default::default()
        };
        let mut composer = Composer::new(vec![], 100);
        let context = ComposerCtx {
            theme: &theme,
            keys: &keys,
            ui: &ui,
            status: &status,
        };
        let view = composer.home_view(welcome::content_width(width), &context);
        let rows = welcome::frame(
            &info,
            width,
            height - 1,
            &theme,
            View {
                live: true,
                ..Default::default()
            },
            view,
            Vec::new(),
        )
        .rows;
        screen(
            &mut out,
            &format!("Home / {name}"),
            &rows_buffer(rows, width, height),
            light,
        );
        let mut risky = info.clone();
        risky.model.clear();
        risky.approval = "auto".into();
        risky.sandbox = "off".into();
        screen(
            &mut out,
            &format!("Setup and isolation / {name}"),
            &rows_buffer(
                welcome::render(
                    &risky,
                    width,
                    &theme,
                    View {
                        max_rows: 12,
                        live: true,
                        ..Default::default()
                    },
                ),
                width,
                12,
            ),
            light,
        );
        screen(
            &mut out,
            &format!("Short home selection / {name}"),
            &rows_buffer(
                welcome::render(
                    &info,
                    width,
                    &theme,
                    View {
                        selected: Some(2),
                        max_rows: 3,
                        live: true,
                        ..Default::default()
                    },
                ),
                width,
                3,
            ),
            light,
        );
        status.phase = Phase::Working;
        status.activity = "Inspecting related tests".into();
        status.elapsed_secs = 12.0;
        composer.set_busy(true);
        composer.set_draft("Keep the existing API compatible");
        let view = composer.view(
            width,
            &ComposerCtx {
                theme: &theme,
                keys: &keys,
                ui: &ui,
                status: &status,
            },
        );
        screen(
            &mut out,
            &format!("Working composer / {name}"),
            &rows_buffer(view.rows, width, 6),
            light,
        );
        for phase in [
            dial_agent::agent::RequestPhase::Waiting,
            dial_agent::agent::RequestPhase::Backoff,
        ] {
            let mut phase_status = status.clone();
            phase_status.activity = phase.label().into();
            if phase == dial_agent::agent::RequestPhase::Backoff {
                phase_status.provider_retry = Some(dial_ui::ui::status::ProviderRetry {
                    attempt: 4,
                    maximum: "10".into(),
                    ready_at: std::time::Instant::now() + std::time::Duration::from_secs(30),
                    stop_key: "Ctrl+C".into(),
                });
            }
            let view = composer.view(
                width,
                &ComposerCtx {
                    theme: &theme,
                    keys: &keys,
                    ui: &ui,
                    status: &phase_status,
                },
            );
            screen(
                &mut out,
                &format!("Inference {} / {name}", phase.label()),
                &rows_buffer(view.rows, width, 6),
                light,
            );
        }
        let mut wait_status = status.clone();
        wait_status.background_wait = Some(dial_ui::ui::status::WorkWait {
            label: "jobs check-42; workers review".into(),
            started: std::time::Instant::now() - std::time::Duration::from_secs(65),
        });
        let wait_view = composer.view(
            width,
            &ComposerCtx {
                theme: &theme,
                keys: &keys,
                ui: &ui,
                status: &wait_status,
            },
        );
        screen(
            &mut out,
            &format!("Owned work wait / {name}"),
            &rows_buffer(wait_view.rows, width, 6),
            light,
        );
        let working_ctx = ComposerCtx {
            theme: &theme,
            keys: &keys,
            ui: &ui,
            status: &status,
        };
        composer.handle_key(
            crossterm::event::KeyEvent::new(
                crossterm::event::KeyCode::Enter,
                crossterm::event::KeyModifiers::NONE,
            ),
            &working_ctx,
        );
        screen(
            &mut out,
            &format!("Choose message intent / {name}"),
            &rows_buffer(composer.view(width, &working_ctx).rows, width, 12),
            light,
        );
        composer.handle_key(
            crossterm::event::KeyEvent::new(
                crossterm::event::KeyCode::Esc,
                crossterm::event::KeyModifiers::NONE,
            ),
            &working_ctx,
        );
        composer.set_busy_send(BusySend::Redirect);
        screen(
            &mut out,
            &format!("Busy send preference: steer / {name}"),
            &rows_buffer(composer.view(width, &working_ctx).rows, width, 8),
            light,
        );
        composer.set_busy_send(BusySend::Choose);
        // Explicit redirect is the second selectable intent; stages remain controller-reported.
        let key =
            |code| crossterm::event::KeyEvent::new(code, crossterm::event::KeyModifiers::NONE);
        composer.handle_key(key(crossterm::event::KeyCode::Enter), &working_ctx);
        composer.handle_key(key(crossterm::event::KeyCode::Down), &working_ctx);
        composer.handle_key(key(crossterm::event::KeyCode::Enter), &working_ctx);
        screen(
            &mut out,
            &format!("Steer now: pending / {name}"),
            &rows_buffer(composer.view(width, &working_ctx).rows, width, 8),
            light,
        );
        let steer = composer.take_explicit_steering();
        for text in &steer {
            composer.mark_explicit(text, SteerStage::Received);
        }
        screen(
            &mut out,
            &format!("Steer now: received / {name}"),
            &rows_buffer(composer.view(width, &working_ctx).rows, width, 8),
            light,
        );
        for text in &steer {
            composer.mark_explicit(text, SteerStage::Applied);
        }
        screen(
            &mut out,
            &format!("Steer now: applied / {name}"),
            &rows_buffer(composer.view(width, &working_ctx).rows, width, 8),
            light,
        );
        composer.set_draft("");
        let view = composer.view(
            width,
            &ComposerCtx {
                theme: &theme,
                keys: &keys,
                ui: &ui,
                status: &status,
            },
        );
        screen(
            &mut out,
            &format!("Empty working composer / {name}"),
            &rows_buffer(view.rows, width, 6),
            light,
        );
        let mut transcript = Transcript::new();
        transcript.push_user("Keep the existing API compatible.");
        transcript.tool_start("check", "bash", "cargo test", r#"{"command":"cargo test"}"#);
        transcript.tool_end("check", "test result: ok. 18 passed; 0 failed", false, 1.2);
        transcript.tool_start(
            "docs",
            "mcp__context7__query-docs",
            "Look up API compatibility",
            r#"{"libraryId":"/example/sdk","query":"compatible API"}"#,
        );
        transcript.tool_end("docs", "The SDK retains the existing API.", false, 0.8);
        transcript.tool_start(
            "docs-error",
            "mcp__docs__search",
            "Search migration guide",
            r#"{"query":"migration"}"#,
        );
        transcript.tool_end(
            "docs-error",
            "Service unavailable: request timed out.",
            true,
            1.1,
        );
        transcript.assistant_delta("The parser changed; its final recorded check is stale and failed. Review before continuing.");
        transcript.completion(dial_ui::ui::transcript::TurnOutcome {
            status: "blocked".into(),
            changed_files: 2,
            open_tasks: 1,
            receipt: Some(dial_ui::ui::transcript::TurnReceipt {
                paths: vec!["src/parser.rs".into(), "tests/parser.rs".into()],
                check: dial_ui::ui::transcript::ReceiptCheck::Failed,
                check_label: "1 check failed (stale)".into(),
                check_target: Some("parser-check".into()),
            }),
            handoff: vec![
                "Changed: src/parser.rs, tests/parser.rs".into(),
                "Checks: failed · freshness stale · parser-check failed".into(),
                "Blocked: inspect failing parser fixture".into(),
                "Outside /undo: 1 shell command may have changed files".into(),
                "Next: send a follow-up message after inspecting the retained failure and effects; continue only unfinished work, not the whole turn · /review files · /undo (checkpointed edits only)"
                    .into(),
            ],
            ..Default::default()
        });
        transcript.turn_stats(dial_ui::ui::transcript::TurnStats {
            clock: "2026-11-06 18:00:00".into(),
            elapsed_secs: 2.0,
            prompt_tokens: None,
            output_tokens: None,
            tokens_per_second: None,
            inference_timing: Default::default(),
            outcome: None,
        });
        transcript.finish_turn();
        let rows = transcript
            .take_settled_with_images(
                width,
                &TranscriptCtx {
                    theme: &theme,
                    ui: &ui,
                    tick: 0,
                    tools_expanded: false,
                    expand_key: &keys.label(dial_ui::ui::keys::Action::ToolsExpand),
                },
            )
            .0;
        screen(
            &mut out,
            &format!("Work evidence / {name}"),
            &rows_buffer(rows, width, 22),
            light,
        );
        // The verify and git cards: a clean verify, a failing one, and git's own status and diff.
        let mut cards = Transcript::new();
        cards.push_user("Check the parser fix and show me what changed.");
        let verify = |cards: &mut Transcript, id: &str, text: &str, results: serde_json::Value| {
            let args = serde_json::json!({ "targets": ["cargo check", "cargo test -p parser"] });
            cards.tool_start(id, "verify", "2 checks", &args.to_string());
            let failed = text.contains("code_failed");
            cards.tool_end(id, text, failed, 14.2);
            let passed = results
                .as_array()
                .map_or(0, |r| r.iter().filter(|r| r["status"] == "passed").count());
            let output = dial_core::runtime::tool_output::ToolOutput {
                execution: Default::default(),
                text: text.into(),
                is_error: failed,
                data: Some(serde_json::json!({
                    "counts": { "passed": passed, "failed": 2 - passed },
                    "results": results,
                })),
            };
            let view =
                dial_tools::tools::surface::presentation::render_result("verify", &args, &output);
            cards.tool_result_view(id, &view);
        };
        verify(
            &mut cards,
            "v1",
            "passed: cargo check\nFinished dev profile\npassed: cargo test -p parser\ntest result: ok. 12 passed; 0 failed",
            serde_json::json!([
                { "status": "passed", "name": "cargo check" },
                { "status": "passed", "name": "cargo test -p parser" },
            ]),
        );
        verify(
            &mut cards,
            "v2",
            "passed: cargo check\nFinished dev profile\ncode_failed: cargo test -p parser\n  $ cargo test -p parser\ntest parser::tests::nested ... ok\ntest parser::tests::trailing_comma ... FAILED\n\nfailures:\n\n---- parser::tests::trailing_comma stdout ----\nthread 'parser::tests::trailing_comma' panicked at src/parser.rs:88:9:\nassertion `left == right` failed: trailing comma dropped\n\nfailures:\n    parser::tests::trailing_comma\n\ntest result: FAILED. 11 passed; 1 failed",
            serde_json::json!([
                { "status": "passed", "name": "cargo check" },
                { "status": "code_failed", "name": "cargo test -p parser" },
            ]),
        );
        cards.tool_start("gs", "bash", "git status", r#"{"command":"git status"}"#);
        cards.tool_end(
            "gs",
            "On branch main\nYour branch is ahead of 'origin/main' by 2 commits.\n  (use \"git push\" to publish your local commits)\n\nChanges to be committed:\n  (use \"git restore --staged <file>...\" to unstage)\n\tnew file:   src/lexer.rs\n\nChanges not staged for commit:\n  (use \"git add <file>...\" to update what will be committed)\n\tmodified:   src/parser.rs\n\tmodified:   tests/parser.rs\n\nUntracked files:\n  (use \"git add <file>...\" to include in what will be committed)\n\tnotes.md\n",
            false,
            0.1,
        );
        cards.tool_start("gd", "bash", "git diff", r#"{"command":"git diff"}"#);
        cards.tool_end(
            "gd",
            "diff --git a/src/parser.rs b/src/parser.rs\nindex 1a2b3c4..5d6e7f8 100644\n--- a/src/parser.rs\n+++ b/src/parser.rs\n@@ -85,3 +85,4 @@ fn list(&mut self) {\n-        if self.peek() == Comma { break; }\n+        if self.peek() == Comma {\n+            self.bump();\n+        }\n         items.push(item);\ndiff --git a/tests/parser.rs b/tests/parser.rs\nindex 9a8b7c6..1f2e3d4 100644\n--- a/tests/parser.rs\n+++ b/tests/parser.rs\n@@ -10,0 +11,3 @@\n+#[test]\n+fn trailing_comma() { assert_eq!(parse(\"[1,]\"), vec![1]); }\n+\n",
            false,
            0.1,
        );
        cards.finish_turn();
        let rows = cards
            .take_settled_with_images(
                width,
                &TranscriptCtx {
                    theme: &theme,
                    ui: &ui,
                    tick: 0,
                    tools_expanded: false,
                    expand_key: &keys.label(dial_ui::ui::keys::Action::ToolsExpand),
                },
            )
            .0;
        screen(
            &mut out,
            &format!("Verify and git cards / {name}"),
            &rows_buffer(rows, width, 30),
            light,
        );
        // Every kind of activity in one turn: grouped lookups, framed heavy calls, a sent note,
        // a failure, and a command still running (so the live view, not scrollback, is drawn).
        let mut lifecycle = Transcript::new();
        lifecycle
            .push_user("Find why the parser drops trailing commas, fix it, tell the reviewer.");
        for (id, path) in [
            ("r1", "src/parser.rs"),
            ("r2", "src/lexer.rs"),
            ("r3", "tests/commas.rs"),
        ] {
            lifecycle.tool_start(id, "read", path, &format!(r#"{{"path":"{path}"}}"#));
            lifecycle.tool_end(id, "1:fn parse() {}\n2:fn next() {}", false, 0.02);
        }
        for (id, pattern) in [("s1", "trailing"), ("s2", "Comma")] {
            lifecycle.tool_start(
                id,
                "grep",
                pattern,
                &format!(r#"{{"pattern":"{pattern}"}}"#),
            );
            lifecycle.tool_end(id, "src/parser.rs:88: match tok", false, 0.03);
        }
        lifecycle.tool_start(
            "w1",
            "write",
            "tests/trailing.rs",
            r##"{"path":"tests/trailing.rs","content":"#[test]\nfn trailing_comma() {\n    assert!(parse(\"[1,]\").is_ok());\n}\n"}"##,
        );
        lifecycle.tool_end("w1", "created tests/trailing.rs", false, 0.01);
        lifecycle.tool_start(
            "t1",
            "bash",
            "cargo test trailing",
            r#"{"command":"cargo test trailing"}"#,
        );
        lifecycle.tool_end(
            "t1",
            "test trailing_comma ... FAILED\nassertion failed: parse(\"[1,]\").is_ok()\n[exit code: 101]",
            true,
            2.4,
        );
        lifecycle.tool_start(
            "m1",
            "message",
            "",
            r#"{"to":"all","text":"Parser fix incoming; please hold reviews of src/parser.rs."}"#,
        );
        lifecycle.tool_end(
            "m1",
            r#"{"receipts":[{"to":"reviewer","status":"queued"},{"to":"scout#2","status":"refused","reason":"not running"}]}"#,
            false,
            0.01,
        );
        lifecycle.notice(
            "Notice",
            "Message from reviewer to parent: Ready for the parser fix.",
        );
        lifecycle.notice(
            "Notice",
            "Project peer session-42 sent a coordination message.",
        );
        lifecycle.tool_start(
            "skill",
            "skill",
            "rust-best-practices",
            r#"{"name":"rust-best-practices"}"#,
        );
        lifecycle.tool_end("skill", "Skill instructions loaded", false, 0.01);
        for (id, file) in [
            ("skill-11", "references/handbook-11.md"),
            ("skill-04", "references/handbook-04.md"),
        ] {
            lifecycle.tool_start(
                id,
                "skill",
                "rust-best-practices",
                &format!(r#"{{"name":"rust-best-practices","file":"{file}"}}"#),
            );
            lifecycle.tool_end(id, "Skill reference loaded", false, 0.01);
        }
        lifecycle.tool_start("workers", "task", "3 workers", r#"{"action":"start"}"#);
        lifecycle.tool_end("workers", "Workers started", false, 0.1);
        lifecycle.tool_data("workers", &serde_json::json!([
            {"name":"scout#1","status":"done","elapsed_ms":1200,"result":"Found the trailing comma branch.","assignment":{"task":"Inspect parser"}},
            {"name":"reviewer","status":"running","elapsed_ms":2400,"assignment":{"task":"Review fix"}},
            {"name":"tester","status":"failed","elapsed_ms":800,"result":"Fixture unavailable.","assignment":{"task":"Run fixture"}}
        ]));
        lifecycle.tool_start("t2", "bash", "cargo test", r#"{"command":"cargo test"}"#);
        let (rows, _) = lifecycle.document(
            width,
            &TranscriptCtx {
                theme: &theme,
                ui: &ui,
                tick: 0,
                tools_expanded: false,
                expand_key: &keys.label(dial_ui::ui::keys::Action::ToolsExpand),
            },
        );
        screen(
            &mut out,
            &format!("Tool lifecycle / {name}"),
            &rows_buffer(rows, width, 48),
            light,
        );
        if width as usize >= work_panel::MIN_WIDTH {
            let tab_key = keys.label(dial_ui::ui::keys::Action::WorkTab);
            let facts = Facts {
                approval: "ask",
                approval_meaning: dial_llm::config::types::Approval::Ask.description(),
                sandbox: "workspace",
                tab_key: &tab_key,
                cycle_key: "Shift+Tab",
            };
            let mut panel_plan = TodoList::new();
            panel_plan.call(&serde_json::json!({"op": "set", "tasks": [
                {"content": "Map the renderer"},
                {"content": "Draw the cards"},
                {"content": "Write the docs"},
            ]}));
            panel_plan.call(&serde_json::json!({"op": "done", "finding": "Paint owns the live region", "evidence": ["src/paint.rs:195"]}));
            for tab in Tab::ALL {
                let panel =
                    work_panel::rows(&panel_plan, &facts, tab, width as usize, 14, &theme, None);
                screen(
                    &mut out,
                    &format!("Work panel {} / {name}", tab.label()),
                    &rows_buffer(panel, width, 14),
                    light,
                );
            }
            let mut one = TodoList::new();
            one.call(&serde_json::json!({"op": "set", "tasks": [{"content": "Write the docs"}]}));
            let short = work_panel::rows(&one, &facts, Tab::Plan, width as usize, 6, &theme, None);
            screen(
                &mut out,
                &format!("Work panel short, one pending / {name}"),
                &rows_buffer(short, width, 6),
                light,
            );
        }
        let request = QuestionRequest {
            question_id: "review".into(),
            generation: 0,
            session_id: "fixture".into(),
            owner_task_id: None,
            questions: vec![Question {
                id: "direction".into(),
                header: None,
                question: "Which change should come first?".into(),
                options: (1..=12)
                    .map(|n| QuestionOption {
                        label: format!("Choice {n}"),
                        description: None,
                        preview: None,
                    })
                    .collect(),
                multi: false,
                recommended: Some(11),
            }],
            timeout_seconds: 0,
            notify: false,
        };
        let dialog = Dialog::new(&request, std::path::Path::new("."));
        screen(
            &mut out,
            &format!("Short question selection / {name}"),
            &rows_buffer(
                dial_ui::ui::questions::framed_with_roles(
                    dialog.rows_with_roles(width as usize, 6, theme.glyphs()),
                    width as usize,
                    6,
                    &theme,
                ),
                width,
                6,
            ),
            light,
        );
        let picker = Picker::new(vec![], vec![], "", "", false);
        screen(
            &mut out,
            &format!("Empty sessions / {name}"),
            &rows_buffer(
                picker.rows(width as usize, height as usize, &theme),
                width,
                height,
            ),
            light,
        );
        let mut help_picker = Picker::new(vec![], vec![], "", "", false).with_keys(&keys);
        let help_height = 10;
        help_picker.handle(
            &crossterm::event::Event::Key(crossterm::event::KeyEvent::new(
                crossterm::event::KeyCode::F(1),
                crossterm::event::KeyModifiers::NONE,
            )),
            help_height,
        );
        screen(
            &mut out,
            &format!("Short session help / {name}"),
            &rows_buffer(
                help_picker.rows(width as usize, help_height, &theme),
                width,
                help_height as u16,
            ),
            light,
        );
        let preview = |_: &UiConfig, _: u16| ratatui::text::Line::default();
        let ctx = DrawCtx {
            theme: &theme,
            keys: &keys,
            status: &status,
            preview_status: &preview,
        };
        let mut history_search = HistorySearchOverlay::new(
            "checkpoint review".into(),
            vec![SearchHit {
                session_id: "fixture-prior-conversation".into(),
                entry_id: "fixture-message-42".into(),
                preview: "Review the checkpoint changes before continuing. Opening this conversation keeps its current branch head; this matched message is a read-only preview, not a rewind destination.".into(),
                role: "user".into(),
                snippet: "Review the checkpoint changes before continuing".into(),
                when: "2026-10-01 10:00".into(),
            }],
            true,
        );
        let mut ux_terminal = Terminal::new(TestBackend::new(width, height))?;
        ux_terminal.draw(|f| history_search.draw(f, &ctx))?;
        screen(
            &mut out,
            &format!("Selectable history / {name}"),
            ux_terminal.backend().buffer(),
            light,
        );
        // Inject synthetic adapter output into the actual asynchronous Composer component.
        // This sheet reviews rendering; the PTY suite checks real attachment expansion.
        let mut attachment_composer = Composer::new(vec![], 100);
        attachment_composer.set_attachment_provider(Some(
            dial_ui::ui::composer::attachments::Provider {
                candidates: std::sync::Arc::new(|text| text.contains('@')),
                preview: std::sync::Arc::new(|_, _| dial_ui::ui::composer::attachments::Preview {
                    summary: format!(
                        "{} · estimated 2400 tokens",
                        dial_ui::ui::composer::attachments::count_summary(1, 1, 1)
                    ),
                    issues: vec!["large.txt truncated; missing.txt unavailable".into()],
                    items: vec![dial_ui::ui::composer::attachments::PreviewItem {
                        reference: "@missing.txt".into(),
                        detail: "File · Skipped · fixture missing file".into(),
                    }],
                }),
                remove: std::sync::Arc::new(|text, reference| Some(text.replace(reference, ""))),
            },
        ));
        attachment_composer.set_draft("Review @src/main.rs @large.txt @missing.txt");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while attachment_composer.attachment_items().is_empty()
            && std::time::Instant::now() < deadline
        {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        anyhow::ensure!(
            !attachment_composer.attachment_items().is_empty(),
            "synthetic attachment preview did not settle"
        );
        let attachment_view = attachment_composer.view(
            width,
            &ComposerCtx {
                theme: &theme,
                keys: &keys,
                ui: &ui,
                status: &status,
            },
        );
        screen(
            &mut out,
            &format!("Attachment warning (synthetic adapter) / {name}"),
            &rows_buffer(attachment_view.rows, width, 8),
            light,
        );
        let mut plan = TodoList::new();
        plan.call(&serde_json::json!({"op":"set", "tasks":[
            {"content":"Locate the compatibility boundary", "phase":"Investigate"},
            {"content":"Implement the adapter without breaking callers", "phase":"Implement"},
            {"content":"Run the provider integration checks"},
            {"content":"Verify the local regression suite"}
        ]}));
        plan.call(&serde_json::json!({"op":"done", "finding":"The public interface must stay stable", "evidence":["src/api.rs:42"]}));
        plan.call(&serde_json::json!({"op":"block", "index":3, "reason":"Provider credentials are unavailable; no live check was run."}));
        screen(
            &mut out,
            &format!("Focused work summary / {name}"),
            &rows_buffer(
                dial_ui::ui::tasks::rows(&plan, width as usize, &theme, None, 4),
                width,
                4,
            ),
            light,
        );
        let mut plan_overlay =
            PaletteOverlay::choice(dial_ui::ui::tasks::plan_picker(&plan).unwrap());
        let mut plan_terminal = Terminal::new(TestBackend::new(width, height))?;
        plan_terminal.draw(|f| plan_overlay.draw(f, &ctx))?;
        screen(
            &mut out,
            &format!("Interactive work plan / {name}"),
            plan_terminal.backend().buffer(),
            light,
        );
        let mut settings = SettingsOverlay::new(
            toml::Table::new(),
            toml::Table::new(),
            toml::Table::new(),
            Scope::Global,
            vec!["dark".into(), "light".into()],
        )
        .coding_only();
        let mut terminal = Terminal::new(TestBackend::new(width, height))?;
        terminal.draw(|f| settings.draw(f, &ctx))?;
        screen(
            &mut out,
            &format!("Settings / {name}"),
            terminal.backend().buffer(),
            light,
        );
        if label == "after" {
            let values: toml::Table = toml::from_str(
                "[memory]\nbackend = 'semantic'\n[model_roles.memory]\nprovider = 'openai'\nmodel = 'extractor'\n[model_roles.embedding]\nprovider = 'ollama'\nmodel = 'embedder'\n",
            )?;
            let mut memory = SettingsOverlay::new(
                values.clone(),
                toml::Table::new(),
                values,
                Scope::Project,
                vec![],
            )
            .with_project_name("dial-example");
            memory.set_hint(
                "memory.backend",
                "Needs setup · fixture prerequisite; no live service test".into(),
            );
            memory.focus_path("memory.backend");
            terminal.draw(|f| memory.draw(f, &ctx))?;
            screen(
                &mut out,
                &format!("Memory landing / {name}"),
                terminal.backend().buffer(),
                light,
            );
            let mut context = SettingsOverlay::new(
                toml::Table::new(),
                toml::Table::new(),
                toml::Table::new(),
                Scope::Global,
                vec![],
            )
            .context_defaults();
            terminal.draw(|f| context.draw(f, &ctx))?;
            screen(
                &mut out,
                &format!("Context and history / {name}"),
                terminal.backend().buffer(),
                light,
            );
            let mut appearance = SettingsOverlay::new(
                toml::Table::new(),
                toml::Table::new(),
                toml::Table::new(),
                Scope::Global,
                vec!["dial-dark".into(), "dial".into()],
            );
            appearance.focus_path("ui.motion");
            appearance.handle(
                &crossterm::event::Event::Key(crossterm::event::KeyEvent::new(
                    crossterm::event::KeyCode::Enter,
                    crossterm::event::KeyModifiers::NONE,
                )),
                &keys,
            );
            appearance.handle(
                &crossterm::event::Event::Key(crossterm::event::KeyEvent::new(
                    crossterm::event::KeyCode::F(4),
                    crossterm::event::KeyModifiers::SHIFT,
                )),
                &keys,
            );
            terminal.draw(|f| appearance.draw(f, &ctx))?;
            screen(
                &mut out,
                &format!("Appearance preview / {name}"),
                terminal.backend().buffer(),
                light,
            );
        }
        settings.handle(&crossterm::event::Event::Paste("ui.theme".into()), &keys);
        settings.handle(
            &crossterm::event::Event::Key(crossterm::event::KeyEvent::new(
                crossterm::event::KeyCode::Enter,
                crossterm::event::KeyModifiers::NONE,
            )),
            &keys,
        );
        settings.handle(&crossterm::event::Event::Paste("dark".into()), &keys);
        terminal.draw(|f| settings.draw(f, &ctx))?;
        screen(
            &mut out,
            &format!("Filtered theme choices / {name}"),
            terminal.backend().buffer(),
            light,
        );
        let mut reasoning_settings = SettingsOverlay::new(
            toml::Table::new(),
            toml::Table::new(),
            toml::Table::new(),
            Scope::Global,
            vec!["dark".into(), "light".into()],
        )
        .coding_only();
        reasoning_settings.handle(
            &crossterm::event::Event::Paste("experimental.reasoning_strategy".into()),
            &keys,
        );
        terminal.draw(|f| reasoning_settings.draw(f, &ctx))?;
        screen(
            &mut out,
            &format!("Reasoning strategy setting / {name}"),
            terminal.backend().buffer(),
            light,
        );
        reasoning_settings.handle(
            &crossterm::event::Event::Key(crossterm::event::KeyEvent::new(
                crossterm::event::KeyCode::Enter,
                crossterm::event::KeyModifiers::NONE,
            )),
            &keys,
        );
        terminal.draw(|f| reasoning_settings.draw(f, &ctx))?;
        screen(
            &mut out,
            &format!("Reasoning strategy choices / {name}"),
            terminal.backend().buffer(),
            light,
        );
        let entries = [
            ("model", "Select a model"),
            ("providers", "Connect a provider"),
            ("settings", "Change preferences"),
            ("sessions", "Continue a conversation"),
            ("permissions", "Manage tool permissions"),
            ("todo", "Inspect the work plan and evidence"),
            ("queue", "Manage queued messages"),
            ("workers", "Manage workers"),
            ("changes", "Inspect changed files"),
            ("review", "Review the current changes"),
        ]
        .into_iter()
        .map(|(name, description)| PaletteEntry {
            command: CommandEntry {
                name: name.into(),
                description: description.into(),
                kind: CommandKind::Builtin,
                args_hint: None,
            },
            during_turn: "Runs after this turn.",
        })
        .collect();
        let mut palette = PaletteOverlay::new(entries, false);
        // Exercise the real worker projections without adding renderer-only production setters.
        let snapshot = HubSnapshot {
            agents: (1..=5)
                .map(|n| AgentEntry {
                    id: format!("task-{n}"),
                    name: if n == 5 {
                        "Needs your direction".into()
                    } else {
                        format!("Worker {n}")
                    },
                    agent: "worker".into(),
                    task: "Preserve public APIs while improving the execution path".into(),
                    status: if n == 5 {
                        AgentStatus::Waiting
                    } else {
                        AgentStatus::Running
                    },
                    current: Some(if n == 5 {
                        "Approval required before execution".into()
                    } else {
                        "Inspecting affected callers".into()
                    }),
                    cancellable: true,
                    steerable: true,
                    ..Default::default()
                })
                .collect(),
            totals: Totals {
                running: 5,
                total: 5,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut workers = SubagentsOverlay::new();
        workers.set_snapshot(snapshot.clone());
        terminal.draw(|f| workers.draw(f, &ctx))?;
        screen(
            &mut out,
            &format!("Worker roster / {name}"),
            terminal.backend().buffer(),
            light,
        );
        workers.handle(
            &crossterm::event::Event::Key(crossterm::event::KeyEvent::new(
                crossterm::event::KeyCode::PageDown,
                crossterm::event::KeyModifiers::NONE,
            )),
            &keys,
        );
        terminal.draw(|f| workers.draw(f, &ctx))?;
        screen(
            &mut out,
            &format!("Worker roster after paging / {name}"),
            terminal.backend().buffer(),
            light,
        );
        let fixture = tempfile::tempdir()?;
        let layout = dial_llm::config::paths::Layout::with_user_dir(
            fixture.path(),
            fixture.path().join("state"),
        )?;
        let runtime = dial_core::runtime::Tree::default();
        for agent in snapshot.agents {
            runtime.start("worker", &agent.name, None).settle(String::new(), Some(serde_json::json!({
                "id": agent.id,
                "name": agent.name,
                "task": agent.task,
                "status": if agent.status == AgentStatus::Waiting { "needs_input" } else { "running" },
                "current": agent.current,
            })), if agent.status == AgentStatus::Waiting { dial_core::runtime::Phase::NeedsInput } else { dial_core::runtime::Phase::Running });
        }
        let mut board = WorkerBoard::default();
        board.refresh(
            std::time::Instant::now(),
            &layout,
            "gallery",
            &runtime,
            None,
        );
        let pins = dial_ui::ui::worker_pins::rows(
            &board,
            width as usize,
            3,
            dial_llm::llm::model_config::PinnedWorkers::Collapsed,
            true,
            0,
            &theme,
        );
        screen(
            &mut out,
            &format!("Tight worker summary / {name}"),
            &rows_buffer(pins, width, 3),
            light,
        );
        terminal.draw(|f| palette.draw(f, &ctx))?;
        screen(
            &mut out,
            &format!("Action palette / {name}"),
            terminal.backend().buffer(),
            light,
        );
        palette.handle(
            &crossterm::event::Event::Paste("no-such-action".into()),
            &keys,
        );
        terminal.draw(|f| palette.draw(f, &ctx))?;
        screen(
            &mut out,
            &format!("Empty action search / {name}"),
            terminal.backend().buffer(),
            light,
        );
        let sessions: Vec<SessionInfo> = [
            (
                "a1",
                "Fix flaky retry in the HTTP client",
                6,
                "2026-01-02T09:00:00Z",
            ),
            (
                "b2",
                "Explain the build pipeline",
                2,
                "2026-01-01T12:00:00Z",
            ),
            ("c3", "", 0, "2025-12-20T08:00:00Z"),
            (
                "d4",
                "Migrate settings storage to TOML",
                14,
                "2025-11-03T16:00:00Z",
            ),
        ]
        .into_iter()
        .map(|(id, title, requests, updated)| SessionInfo {
            id: id.into(),
            path: format!("/{id}.jsonl").into(),
            started: updated.into(),
            updated: updated.into(),
            journal_updated_at: updated.into(),
            title: title.into(),
            messages: requests * 2,
            user_messages: requests,
            model: "local/qwen3.5-9b".into(),
            parent_id: None,
            first_message: title.into(),
            last_message: "Keep the public retry API stable".into(),
            last_answer: "The retry loop now honours the deadline.".into(),
            project: "~/projects/atlas".into(),
        })
        .collect();
        let picker = Picker::new(sessions, vec!["d4".into()], "b2", "", false);
        screen(
            &mut out,
            &format!("Sessions / {name}"),
            &rows_buffer(
                picker.rows(width as usize, height as usize, &theme),
                width,
                height,
            ),
            light,
        );
        // Realistic endpoints, so the locality the panels derive from them is the real one.
        let endpoint = |provider: &str| match provider {
            "openai" => "https://api.openai.com/v1".to_owned(),
            "ollama" => "http://127.0.0.1:11434/v1".to_owned(),
            "lm-studio" => "http://127.0.0.1:1234/v1".to_owned(),
            "llama.cpp" => "http://127.0.0.1:8081/v1".to_owned(),
            _ => "http://127.0.0.1:8080/v1".to_owned(),
        };
        let entry = |provider: &str, model: &str, source: &str, available: bool| ModelEntry {
            selection: ModelSelection {
                provider: provider.into(),
                model: model.into(),
                base_url: Some(endpoint(provider)),
                context_window: Some(32768),
                ..ModelSelection::default()
            },
            label: model.into(),
            source: source.into(),
            available,
            metadata: Default::default(),
        };
        let provider_status =
            |id: &str, label: &str, state: &str, models: usize, detail: &str| ProviderStatus {
                id: id.into(),
                label: label.into(),
                base_url: Some(endpoint(id)),
                state: state.into(),
                detail: detail.into(),
                models,
            };
        let discovery = Discovery {
            models: vec![
                entry("local", "qwen3.5-9b", "Local MLX", true),
                entry("ollama", "llama3.2", "Ollama", true),
                entry(
                    "lm-studio",
                    "gemma-3-12b",
                    "LM Studio · loads on first use",
                    true,
                ),
                entry("openai", "gpt-5-mini", "OpenAI (cached, unverified)", false),
            ],
            providers: vec![
                provider_status("local", "Local MLX", "cached", 1, "2 models installed"),
                provider_status("ollama", "Ollama", "reachable", 1, "1 model"),
                provider_status("lm-studio", "LM Studio", "reachable", 1, "1 model"),
                provider_status("openai", "OpenAI", "auth-required", 1, "API key required"),
                provider_status("llama-cpp", "llama.cpp", "unavailable", 0, "Not running"),
            ],
        };
        let main = discovery.models[0].selection.clone();
        let roles = vec![RoleStatus {
            role: "main",
            effective: Some(main.display_name()),
            assigned: Some(main),
            source: RoleSource::Main,
        }];
        let mut models = ModelOverlay::new(Some(discovery.clone()), roles, Scope::Global);
        terminal.draw(|f| models.draw(f, &ctx))?;
        screen(
            &mut out,
            &format!("Models / {name}"),
            terminal.backend().buffer(),
            light,
        );
        models.show_roles();
        terminal.draw(|f| models.draw(f, &ctx))?;
        screen(
            &mut out,
            &format!("Model roles / {name}"),
            terminal.backend().buffer(),
            light,
        );
        let decision = dial_llm::llm::model_config::ROLES
            .iter()
            .position(|(role, _)| *role == "decision")
            .expect("decision role");
        for code in std::iter::repeat_n(crossterm::event::KeyCode::Down, decision)
            .chain(std::iter::once(crossterm::event::KeyCode::Enter))
        {
            models.handle(
                &crossterm::event::Event::Key(crossterm::event::KeyEvent::new(
                    code,
                    crossterm::event::KeyModifiers::NONE,
                )),
                ctx.keys,
            );
        }
        terminal.draw(|f| models.draw(f, &ctx))?;
        screen(
            &mut out,
            &format!("Decision engines / {name}"),
            terminal.backend().buffer(),
            light,
        );
        let mut providers = ProviderOverlay::new(
            Some(discovery),
            Default::default(),
            Box::new(|_| false),
            Scope::Global,
        );
        terminal.draw(|f| providers.draw(f, &ctx))?;
        screen(
            &mut out,
            &format!("Providers / {name}"),
            terminal.backend().buffer(),
            light,
        );
        // Drive the actual wizard without dispatching effects to application services.
        let mut wizard =
            ProviderOverlay::new(None, Default::default(), Box::new(|_| false), Scope::Global);
        let mut wizard_keys = vec![crossterm::event::KeyCode::Char('a')];
        for value in [
            "review-endpoint",
            "Review endpoint",
            "http://127.0.0.1:1234/v1",
            "invalid-env-name",
        ] {
            wizard_keys.extend(value.chars().map(crossterm::event::KeyCode::Char));
            wizard_keys.push(crossterm::event::KeyCode::Enter);
        }
        for code in wizard_keys {
            let outcome = wizard.handle(
                &crossterm::event::Event::Key(crossterm::event::KeyEvent::new(
                    code,
                    crossterm::event::KeyModifiers::NONE,
                )),
                &keys,
            );
            assert!(matches!(outcome, dial_ui::ui::overlay::OverlayEvent::None));
        }
        let mut short_terminal = Terminal::new(TestBackend::new(width, 10))?;
        short_terminal.draw(|f| wizard.draw(f, &ctx))?;
        screen(
            &mut out,
            &format!("Short provider form error / {name}"),
            short_terminal.backend().buffer(),
            light,
        );
        for _ in 0..8 {
            let outcome = wizard.handle(
                &crossterm::event::Event::Key(crossterm::event::KeyEvent::new(
                    crossterm::event::KeyCode::PageDown,
                    crossterm::event::KeyModifiers::NONE,
                )),
                &keys,
            );
            assert!(matches!(outcome, dial_ui::ui::overlay::OverlayEvent::None));
            short_terminal.draw(|f| wizard.draw(f, &ctx))?;
        }
        screen(
            &mut out,
            &format!("Short provider form details / {name}"),
            short_terminal.backend().buffer(),
            light,
        );
        let mut shortcuts = ShortcutOverlay::new();
        terminal.draw(|f| shortcuts.draw(f, &ctx))?;
        screen(
            &mut out,
            &format!("Keyboard shortcuts / {name}"),
            terminal.backend().buffer(),
            light,
        );
        let mut jobs = JobsOverlay::new();
        jobs.set_jobs(vec![
            JobRow {
                name: "test-build".into(),
                command: "cargo test".into(),
                status: "signal 15 observed; output retained".into(),
                process_outcome: Some(dial_core::runtime::execution::ProcessOutcome {
                    started: true,
                    exit_code: None,
                    signal: Some(15),
                    timed_out: false,
                    cancelled: false,
                    output_complete: true,
                }),
                running: false,
                stop_requested: true,
                terminal: false,
                mode: "session".into(),
            },
            JobRow {
                name: "cleanup".into(),
                command: "await tool cleanup".into(),
                status: "still managed until actual completion".into(),
                process_outcome: None,
                running: true,
                stop_requested: true,
                terminal: false,
                mode: "session".into(),
            },
        ]);
        terminal.draw(|f| jobs.draw(f, &ctx))?;
        screen(
            &mut out,
            &format!("Retained Stop outcomes / {name}"),
            terminal.backend().buffer(),
            light,
        );
        jobs.handle(
            &crossterm::event::Event::Key(crossterm::event::KeyEvent::new(
                crossterm::event::KeyCode::Enter,
                crossterm::event::KeyModifiers::NONE,
            )),
            &keys,
        );
        jobs.set_screen(
            vec!["Compiling fixture".into(), "Last output before stop".into()],
            None,
        );
        terminal.draw(|f| jobs.draw(f, &ctx))?;
        screen(
            &mut out,
            &format!("Stopped job retained output / {name}"),
            terminal.backend().buffer(),
            light,
        );
        let saved: dial_ui::ui::composer::recovery::RecoverySnapshot =
            serde_json::from_value(serde_json::json!({
                "draft": "Fix the parser without changing its API",
                "queued": [["Then run the focused tests", true]],
            }))?;
        let mut recovery_preview = Transcript::new();
        recovery_preview.notice(
            "Saved input preview content (not a confirmation)",
            &saved.preview_text(),
        );
        let rows = recovery_preview
            .take_settled_with_images(
                width,
                &TranscriptCtx {
                    theme: &theme,
                    ui: &ui,
                    tick: 0,
                    tools_expanded: false,
                    expand_key: &keys.label(dial_ui::ui::keys::Action::ToolsExpand),
                },
            )
            .0;
        screen(
            &mut out,
            &format!("Saved input content / {name}"),
            &rows_buffer(rows, width, 20),
            light,
        );
        let mut answered = Transcript::new();
        answered.push_user("Why is the optional live diagnostic still pending?");
        answered.assistant_delta("The local implementation is delivered. The live diagnostic is an optional follow-up awaiting separate approval; it does not block this answer.");
        answered.finish_turn();
        answered.notice("Notice", "Outstanding work retained: 0 execution step(s), 0 required deliverable(s), 1 optional follow-up(s). This answer does not mark that work complete.\n1. Run the live diagnostic once approved");
        answered.turn_stats(dial_ui::ui::transcript::TurnStats {
            clock: String::new(),
            elapsed_secs: 1.0,
            prompt_tokens: None,
            output_tokens: None,
            tokens_per_second: None,
            inference_timing: Default::default(),
            outcome: Some(dial_ui::ui::transcript::TurnOutcome {
                status: "answered".into(),
                open_tasks: 1,
                ..Default::default()
            }),
        });
        let rows = answered
            .take_settled_with_images(
                width,
                &TranscriptCtx {
                    theme: &theme,
                    ui: &ui,
                    tick: 0,
                    tools_expanded: false,
                    expand_key: &keys.label(dial_ui::ui::keys::Action::ToolsExpand),
                },
            )
            .0;
        screen(
            &mut out,
            &format!("Answer with optional follow-up / {name}"),
            &rows_buffer(rows, width, 16),
            light,
        );
        let mut markdown_transcript = Transcript::new();
        markdown_transcript.push_user("Summarize the retry change.");
        markdown_transcript.assistant_delta(
            "## Retry change\n\nThe client now **honours the deadline**:\n\n1. `retry()` stops once the budget is spent.\n2. Errors keep their original cause.\n\n| Case | Before | After |\n| --- | --- | --- |\n| timeout | retried forever | stops at deadline |\n\n```rust\nlet left = deadline.saturating_duration_since(now);\n```\n\n> Callers that relied on unlimited retries must pass an explicit budget.",
        );
        markdown_transcript.finish_turn();
        let rows = markdown_transcript
            .take_settled_with_images(
                width,
                &TranscriptCtx {
                    theme: &theme,
                    ui: &ui,
                    tick: 0,
                    tools_expanded: false,
                    expand_key: &keys.label(dial_ui::ui::keys::Action::ToolsExpand),
                },
            )
            .0;
        screen(
            &mut out,
            &format!("Answer formatting / {name}"),
            &rows_buffer(rows, width, 24),
            light,
        );
        // Exercise the actual streaming/spill path, not only a settled markdown render.
        let mut streaming = Transcript::new();
        let expand_key = keys.label(dial_ui::ui::keys::Action::ToolsExpand);
        let streaming_ctx = TranscriptCtx {
            theme: &theme,
            ui: &ui,
            tick: 0,
            tools_expanded: false,
            expand_key: &expand_key,
        };
        let mut history = Vec::new();
        let mut tail = Vec::new();
        for paragraph in 1..=12 {
            streaming.assistant_delta_at(
                &format!("Paragraph {paragraph}: streaming **styled text** into scrollback while the live tail stays visible.\n\n"),
                "2026-10-01T10:01:00.000Z",
            );
            let (spilled, live) = streaming.live(width, &streaming_ctx, 8);
            history.extend(spilled);
            tail = live;
        }
        screen(
            &mut out,
            &format!("Streaming / {name} / scrollback"),
            &rows_buffer(history, width, 24),
            light,
        );
        screen(
            &mut out,
            &format!("Streaming / {name} / live tail"),
            &rows_buffer(tail, width, 8),
            light,
        );
        let mut diagram_transcript = Transcript::new();
        diagram_transcript.push_user("How does one turn work?");
        diagram_transcript.assistant_delta(
            "```diagram One Dial turn\nuser -> prompt assembly -> model -> answer\nmodel -> tool call -> schema -> approval -> sandbox\nsandbox -> checkpoint -> result -> model\nanswer -> focused checks -> fail -> repair -> model\n```\n\n```diagram Crate layers\n[dial-app] --> [dial-ui] --> [dial-agent]\n                                 |\n                                 v\n[dial-llm] <-- [dial-storage] <-- [dial-tools]\n    |\n    v\n+-------------+\n| dial-core   |\n+-------------+\n```",
        );
        diagram_transcript.finish_turn();
        let rows = diagram_transcript
            .take_settled_with_images(
                width,
                &TranscriptCtx {
                    theme: &theme,
                    ui: &ui,
                    tick: 0,
                    tools_expanded: false,
                    expand_key: &keys.label(dial_ui::ui::keys::Action::ToolsExpand),
                },
            )
            .0;
        screen(
            &mut out,
            &format!("Diagrams / {name}"),
            &rows_buffer(rows, width, 24),
            light,
        );
    }
    // Compact workflow reviews use only synthetic records and never dispatch effects.
    let theme = Theme::builtin("dial-dark").unwrap();
    let status = StatusData::default();
    let ctx = DrawCtx {
        theme: &theme,
        keys: &keys,
        status: &status,
        preview_status: &|_, _| ratatui::text::Line::default(),
    };
    let mut setup = SettingsOverlay::new(
        toml::Table::new(),
        toml::Table::new(),
        toml::Table::new(),
        Scope::Global,
        vec![],
    );
    setup.set_setup_offers(std::collections::BTreeMap::from([(
        "voice.tts.backend".into(),
        dial_ui::ui::overlay::settings::SetupOffer {
            id: "piper".into(),
            title: "Piper".into(),
            preview: "Install the selected speech backend.\nDestination: /synthetic/long-project-name/optional-runtime/programs/piper\nRuns: uv tool install --python /synthetic/python/bin/python3 piper-tts\nDownloads the runtime and its declared dependencies.\nExisting configuration remains unchanged until installation completes.".into(),
        },
    )]));
    assert!(setup.focus_path("voice.tts.backend"));
    let outcome = setup.handle(
        &crossterm::event::Event::Key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('l'),
            crossterm::event::KeyModifiers::CONTROL,
        )),
        &keys,
    );
    assert!(matches!(outcome, dial_ui::ui::overlay::OverlayEvent::None));
    let mut terminal = Terminal::new(TestBackend::new(60, 10))?;
    terminal.draw(|f| setup.draw(f, &ctx))?;
    screen(
        &mut out,
        "Short installation review / 60 × 10",
        terminal.backend().buffer(),
        false,
    );
    let request = QuestionRequest {
        question_id: "long-review".into(),
        generation: 0,
        session_id: "fixture".into(),
        owner_task_id: None,
        questions: vec![Question {
            id: "direction".into(),
            header: None,
            question: "Which approach should we use? The explanation needs to remain available even in a short terminal. Consider maintenance cost, compatibility with existing callers, and what should happen when dependencies are unavailable. Keep the existing behavior until the proposed replacement has been checked. Final constraint: do not discard the saved draft.".into(),
            options: vec![QuestionOption {
                label: "Keep compatibility".into(),
                description: Some("Preserve existing callers while improving the implementation.".into()),
                preview: None,
            }],
            multi: false,
            recommended: None,
        }],
        timeout_seconds: 0,
        notify: false,
    };
    let mut dialog = Dialog::new(&request, std::path::Path::new(".")).with_keys(&keys);
    for (title, pages) in [
        ("Long question / first page", 0),
        ("Long question / last page", 20),
    ] {
        for _ in 0..pages {
            assert!(
                dialog
                    .key(
                        crossterm::event::KeyEvent::new(
                            crossterm::event::KeyCode::PageDown,
                            crossterm::event::KeyModifiers::NONE,
                        ),
                        &keys
                    )
                    .is_none()
            );
        }
        screen(
            &mut out,
            title,
            &rows_buffer(
                dial_ui::ui::questions::framed_with_roles(
                    dialog.rows_with_roles(38, 10, theme.glyphs()),
                    38,
                    10,
                    &theme,
                ),
                38,
                10,
            ),
            false,
        );
    }
    let mut request = request.clone();
    request.questions[0].question = "Which approach should we use?".into();
    request.questions[0].options[0].preview =
        Some("Long preview with compatibility details. ".repeat(12));
    request.questions[0].options.push(QuestionOption {
        label: "Short alternative".into(),
        description: None,
        preview: None,
    });
    let mut dialog = Dialog::new(&request, std::path::Path::new(".")).with_keys(&keys);
    for (title, key) in [
        ("Question stability / long preview", None),
        (
            "Question stability / short preview",
            Some(crossterm::event::KeyCode::Down),
        ),
        (
            "Question custom answer / bordered input",
            Some(crossterm::event::KeyCode::Char('o')),
        ),
    ] {
        if let Some(key) = key {
            assert!(
                dialog
                    .key(
                        crossterm::event::KeyEvent::new(key, crossterm::event::KeyModifiers::NONE),
                        &keys
                    )
                    .is_none()
            );
            if key == crossterm::event::KeyCode::Char('o') {
                dialog.paste("This is my answer, not agent output.\nKeep the existing behavior.");
            }
        }
        screen(
            &mut out,
            title,
            &rows_buffer(
                dial_ui::ui::questions::framed_with_roles(
                    dialog.rows_with_roles(70, 18, theme.glyphs()),
                    70,
                    18,
                    &theme,
                ),
                70,
                18,
            ),
            false,
        );
    }
    let dir = std::env::temp_dir().join("dial-ux-review");
    fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{label}.html"));
    fs::write(&path, out)?;
    fs::write(
        dir.join(format!("{label}.txt")),
        TEXT.lock().unwrap().as_str(),
    )?;
    println!("{}", path.display());
    Ok(())
}
