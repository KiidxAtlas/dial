use super::*;
use crate::llm::model_config::UiConfig;
use crate::ui::testkit::plain;

fn tool(name: &str, state: ToolState) -> Tool {
    Tool {
        id: "call".into(),
        name: name.into(),
        summary: "Lookup".into(),
        presentation: crate::runtime::presentation::Presentation::default(),
        input: "{}".into(),
        state,
        output: "service evidence\nsecond line".into(),
        progress: None,
        elapsed: Some(0.8),
        todo: None,
        agents: Vec::new(),
        outcome: None,
    }
}

#[test]
fn lookup_tree_keeps_recent_targets_and_the_bound_expansion_key() {
    let theme = Theme::builtin("dial-dark").unwrap();
    let ctx = TranscriptCtx {
        theme: &theme,
        ui: &UiConfig::default(),
        tick: 0,
        tools_expanded: false,
        expand_key: "Alt+E",
    };
    let calls: Vec<_> = (0..12)
        .map(|i| {
            let mut call = tool("read", ToolState::Completed);
            call.presentation.label = "Read".into();
            call.presentation.target = format!("file{i}.rs");
            call
        })
        .collect();
    let tools: Vec<_> = calls.iter().collect();
    let short = plain(&lookup_tree(&tools[..5], 40, &ctx));
    assert!(short[2].contains("file1.rs"), "{short:?}");
    for count in [6, 12] {
        let rows = lookup_tree(&tools[..count], 28, &ctx);
        assert!(rows.iter().all(|r| text::line_width(r) <= 28));
        let lines = plain(&rows);
        assert_eq!(lines.len(), 6, "{lines:?}");
        assert!(lines[0].contains(&format!("Read ({count})")));
        assert!(lines[1].contains("file0.rs"));
        assert!(lines[2].contains(&format!("{} more (Alt+E)", count - 4)));
        for (line, i) in lines[3..].iter().zip(count - 3..count) {
            assert!(line.contains(&format!("file{i}.rs")), "{lines:?}");
        }
    }
    let unbound = TranscriptCtx {
        expand_key: "",
        ..ctx
    };
    let lines = plain(&lookup_tree(&tools, 28, &unbound));
    assert_eq!(lines.len(), tools.len() + 1);
    assert!(lines[2].contains("file1.rs"));
}

#[test]
fn answered_work_rows_are_neutral_not_success_or_warning() {
    let theme = Theme::builtin("dial-dark").unwrap();
    let ui = UiConfig::default();
    let ctx = TranscriptCtx {
        theme: &theme,
        ui: &ui,
        tick: 0,
        tools_expanded: false,
        expand_key: "ctrl+o",
    };
    let (glyph, style) = phase_glyph(ToolState::Answered, &ctx);
    assert_eq!(glyph, theme.sym(Sym::Dot));
    assert_eq!(style, theme.fg(Tok::Muted));
}

#[test]
fn mcp_identity_status_evidence_and_bounds() {
    for theme_name in ["dial-dark", "dial", "mono"] {
        for ascii in [false, true] {
            let mut theme = Theme::builtin(theme_name).unwrap();
            if ascii {
                theme = theme.with_glyphs(super::super::theme::Glyphs::Ascii);
            }
            let ui = UiConfig::default();
            for state in [
                ToolState::Running,
                ToolState::Completed,
                ToolState::Failed,
                ToolState::Interrupted,
            ] {
                for expanded in [false, true] {
                    let ctx = TranscriptCtx {
                        theme: &theme,
                        ui: &ui,
                        tick: 0,
                        tools_expanded: expanded,
                        expand_key: "ctrl+o",
                    };
                    let t = tool("mcp__context7__query-docs", state);
                    for width in [0, 1, 5, 6, 12, 38, 80] {
                        let rows = tool_rows(&t, width, &ctx);
                        assert!(
                            rows.iter()
                                .all(|row| text::line_width(row) <= width as usize)
                        );
                    }
                    let rows = tool_rows(&t, 80, &ctx);
                    let rendered = rows
                        .iter()
                        .flat_map(|r| r.spans.iter())
                        .map(|s| s.content.as_ref())
                        .collect::<String>();
                    assert!(rendered.contains("context7"));
                    assert!(rendered.contains("query-docs"));
                    if expanded {
                        assert!(rendered.contains("service evidence"));
                    }
                    if state == ToolState::Failed {
                        assert!(rendered.contains("failed"));
                    }
                    // A service frame: titled top edge naming MCP and the server, sides, bottom.
                    let lines = plain(&rows);
                    let (top, bottom) = (&lines[0], lines.last().unwrap());
                    let (tl, bl, side) = if ascii {
                        ('+', '+', '|')
                    } else {
                        ('╭', '╰', '│')
                    };
                    assert!(top.starts_with(tl) && top.contains("MCP"), "{top:?}");
                    assert!(bottom.starts_with(bl), "{bottom:?}");
                    for row in &lines[1..lines.len() - 1] {
                        assert!(row.starts_with(side) && row.ends_with(side), "{row:?}");
                    }
                    assert_eq!(rows[1].spans[0].style.bg, theme.bg(Tok::PanelBg).bg);
                    if state == ToolState::Failed {
                        let glyph = &rows[1].spans[1];
                        assert_eq!(glyph.style.fg, theme.fg(Tok::Error).fg);
                    }
                }
            }
        }
    }
}

#[test]
fn native_and_incomplete_mcp_names_are_not_service_cards() {
    let theme = Theme::builtin("dial-dark").unwrap();
    let ui = UiConfig::default();
    let ctx = TranscriptCtx {
        theme: &theme,
        ui: &ui,
        tick: 0,
        tools_expanded: false,
        expand_key: "ctrl+o",
    };
    for name in [
        "read",
        "tool_search",
        "mcp_servers",
        "mcp__server",
        "mcp____action",
        "mcp__server__",
    ] {
        let t = tool(name, ToolState::Completed);
        assert_eq!(tool_rows(&t, 80, &ctx), card(&t, 80, &ctx));
    }
}

fn ctx_for<'a>(theme: &'a Theme, ui: &'a UiConfig, expanded: bool) -> TranscriptCtx<'a> {
    TranscriptCtx {
        theme,
        ui,
        tick: 0,
        tools_expanded: expanded,
        expand_key: "Ctrl+O",
    }
}

fn ascii_theme() -> Theme {
    Theme::builtin("dial-dark")
        .unwrap()
        .with_glyphs(super::super::theme::Glyphs::Ascii)
}

/// A framed body row's content, without its sides.
fn inside(row: &str) -> &str {
    row.trim_matches(|c: char| c == '|' || c == '│' || c == ' ')
}

fn settled(name: &str, input: &str, output: &str, failed: bool, secs: f64) -> Tool {
    let mut t = tool(name, ToolState::Running);
    t.input = input.into();
    t.presentation = crate::agent::legacy_tool_presentation(name, "", input);
    let args = serde_json::from_str(input).unwrap_or(serde_json::Value::Null);
    t.presentation = crate::agent::legacy_tool_result(name, &args, output, failed);
    t.state = if failed {
        ToolState::Failed
    } else {
        ToolState::Completed
    };
    t.output = output.into();
    t.elapsed = Some(secs);
    t
}

#[test]
fn result_previews_wrap_on_word_boundaries() {
    let theme = ascii_theme();
    let ui = UiConfig::default();
    let t = settled(
        "bash",
        r#"{"command":"./report.sh"}"#,
        "test result: ok. 18 passed; 0 failed",
        false,
        1.2,
    );
    let rows = plain(&tool_rows(&t, 38, &ctx_for(&theme, &ui, false)));
    assert!(rows.iter().all(|r| !inside(r).ends_with("fai")), "{rows:?}");
    assert!(rows.iter().any(|r| inside(r) == "failed"), "{rows:?}");
}

#[test]
fn narrow_mcp_headers_drop_timing_before_the_target() {
    let theme = ascii_theme();
    let ui = UiConfig::default();
    let t = settled(
        "mcp__docs__search",
        r#"{"query":"migration"}"#,
        "Service unavailable: request timed out.",
        true,
        1.1,
    );
    let rows = plain(&tool_rows(&t, 38, &ctx_for(&theme, &ui, false)));
    assert!(
        rows[0].contains("MCP - docs"),
        "server named in the frame: {rows:?}"
    );
    let head = &rows[1];
    assert!(
        head.contains("search") && head.contains("migration"),
        "action and the whole target stay: {head:?}"
    );
    assert!(
        head.starts_with("| x") && head.contains("failed"),
        "{head:?}"
    );
    assert!(!head.contains("1.1s"), "timing gives way first: {head:?}");
    // With room, everything is shown.
    let wide = plain(&tool_rows(&t, 100, &ctx_for(&theme, &ui, false)));
    assert!(wide[1].contains("failed") && wide[1].contains("1.1s"));
}

#[test]
fn clipped_targets_end_with_an_ellipsis_and_paths_keep_their_file_name() {
    let theme = ascii_theme();
    let ui = UiConfig::default();
    let ctx = ctx_for(&theme, &ui, false);
    let cmd = settled(
        "bash",
        r#"{"command":"cargo build --release --workspace --all-features"}"#,
        "failed\n[exit code: 101]",
        true,
        3.4,
    );
    let rows = plain(&tool_rows(&cmd, 38, &ctx));
    let head = &rows[0];
    assert!(
        head.contains("cargo build") && head.contains("..."),
        "{head:?}"
    );
    let foot = rows.last().unwrap();
    assert!(
        foot.contains("exit 101") && !foot.contains("failed"),
        "the exit code already says it failed: {rows:?}"
    );
    let read = settled(
        "read",
        r#"{"path":"crates/dial-ui/src/ui/overlay/subagents/tests.rs"}"#,
        "1: a",
        false,
        0.1,
    );
    let head = &plain(&tool_rows(&read, 38, &ctx))[0];
    assert!(
        head.contains("...") && head.contains("tests.rs"),
        "{head:?}"
    );
}

#[test]
fn wrapped_diff_lines_hang_under_the_code_column() {
    let theme = Theme::builtin("dial-dark").unwrap();
    let ui = UiConfig::default();
    let output = "[src/lib.rs#EF7D]\nupdated (+1 -1 lines)\n\nchange preview (+1 -1 lines)\n@@ -1,2 +1,2 @@\n fn a() {\n-    old_function_name_that_is_long(argument_one, argument_two);\n+    new();\n";
    let t = settled("edit", r#"{"path":"src/lib.rs"}"#, output, false, 0.1);
    let rows = plain(&tool_rows(&t, 40, &ctx_for(&theme, &ui, false)));
    assert!(rows.last().unwrap().contains("+1 −1"), "{rows:?}");
    let at = rows
        .iter()
        .position(|r| r.contains("old_function"))
        .unwrap();
    let next = &rows[at + 1];
    let code_col = rows[at].find("-    old").unwrap();
    assert!(
        next[..code_col]
            .trim_matches(|c: char| c == ' ' || c == '│')
            .is_empty()
            && !next[code_col..].starts_with(' '),
        "continuation starts at the code column: {rows:?}"
    );
    assert!(
        !rows.iter().any(|r| r.contains("updated (")),
        "the header already states the totals: {rows:?}"
    );
}

#[test]
fn a_finished_plan_is_not_repeated_in_the_transcript() {
    use crate::agent::workflow::todo::TodoList;
    let theme = Theme::builtin("dial-dark").unwrap();
    let ui = UiConfig::default();
    let mut before = TodoList::new();
    before.call(
        &serde_json::json!({"op": "set", "tasks": [{"content": "read"}, {"content": "fix"}]}),
    );
    let mut after = before.clone();
    after.call(&serde_json::json!({"op": "done"}));
    after.call(&serde_json::json!({"op": "done"}));
    let mut t = settled("todo", r#"{"op":"done"}"#, "2/2 done", false, 0.0);
    t.todo = Some(crate::ui::tasks::changes(&before, &after));
    let rows = plain(&tool_rows(&t, 60, &ctx_for(&theme, &ui, false)));
    assert!(rows.is_empty(), "{rows:?}");
}

#[test]
fn heavy_families_are_framed_and_lookups_stay_on_the_gutter() {
    let theme = Theme::builtin("dial-dark").unwrap();
    let ui = UiConfig::default();
    let ctx = ctx_for(&theme, &ui, false);
    for (name, input) in [
        ("bash", r#"{"command":"ls"}"#),
        ("bg", r#"{"action":"list"}"#),
        ("eval", r#"{"code":"1 + 1"}"#),
        ("web_fetch", r#"{"url":"https://example.com"}"#),
    ] {
        for failed in [false, true] {
            let t = settled(name, input, "first\nsecond", failed, 0.4);
            for width in [frame::MIN_W as u16, 40, 80] {
                let rows = tool_rows(&t, width, &ctx);
                assert!(rows.iter().all(|r| text::line_width(r) <= width as usize));
                let lines = plain(&rows);
                assert!(lines[0].starts_with('╭'), "{name} at {width}: {lines:?}");
                assert!(lines.last().unwrap().starts_with('╰'), "{name}: {lines:?}");
            }
            // Below the frame's minimum the call falls back to the gutter row.
            let narrow = plain(&tool_rows(&t, frame::MIN_W as u16 - 1, &ctx));
            assert!(!narrow[0].starts_with('╭'), "{name}: {narrow:?}");
        }
    }
    let read = settled("read", r#"{"path":"a.rs"}"#, "1: fn a() {}", false, 0.1);
    let rows = plain(&tool_rows(&read, 80, &ctx));
    assert!(rows.iter().all(|r| !r.starts_with('╭')), "{rows:?}");
}

#[test]
fn worker_cards_show_phase_chips_totals_time_and_reports() {
    let ui = UiConfig::default();
    for ascii in [false, true] {
        let theme = Theme::dark();
        let theme = if ascii {
            theme.with_glyphs(super::super::theme::Glyphs::Ascii)
        } else {
            theme
        };
        let ctx = TranscriptCtx {
            theme: &theme,
            ui: &ui,
            tick: 0,
            tools_expanded: false,
            expand_key: "ctrl+o",
        };
        // While the call runs its worker is live; once the call returned the same worker is
        // drawn as continuing in the background, because the card freezes in scrollback.
        for (call, running_word, running_fact) in [
            (ToolState::Running, "running", "1 running"),
            (ToolState::Completed, "background", "1 in background"),
        ] {
            let mut t = tool("task", call);
            t.presentation.label = "Workers".into();
            t.presentation.body = crate::runtime::presentation::BodyStyle::Workers;
            t.agents = [
                ("scout", ToolState::Completed, "Found the parser branch."),
                ("reviewer", ToolState::Running, "Reviewing parser"),
                ("tester", ToolState::Failed, "Fixture unavailable."),
                ("fixer", ToolState::Interrupted, ""),
            ]
            .into_iter()
            .map(|(name, state, preview)| AgentRow {
                name: name.into(),
                state,
                preview: preview.into(),
                elapsed_ms: Some(2400),
                tools: 3,
                ..Default::default()
            })
            .collect();
            let rows = plain(&tool_rows(&t, 140, &ctx));
            // Framed: the tally sits on the bottom edge as one chip per state.
            let (top, bottom) = if ascii { ('+', '+') } else { ('╭', '╰') };
            assert!(rows[0].starts_with(top), "{rows:?}");
            let foot = rows.last().unwrap();
            assert!(foot.starts_with(bottom), "{rows:?}");
            for fact in ["1 done", running_fact, "1 failed", "1 interrupted"] {
                assert!(foot.contains(fact), "{rows:?}");
            }
            // Too narrow for a frame: the tally moves back into the gutter header.
            let narrow = plain(&tool_rows(&t, 39, &ctx));
            assert!(!narrow[0].starts_with(top), "{narrow:?}");
            assert!(narrow[0].contains("Workers"), "{narrow:?}");
            for (name, phase) in [
                ("scout", "done"),
                ("reviewer", running_word),
                ("tester", "failed"),
                ("fixer", "interrupted"),
            ] {
                let chip = frame::chip(&theme, phase, Tok::Muted).content.into_owned();
                assert!(
                    rows.iter()
                        .any(|r| r.contains(name) && r.contains(&chip) && r.contains("2s")),
                    "{rows:?}"
                );
            }
            if !ascii {
                let spinning = rows.iter().any(|r| r.contains(theme.spinner(0)));
                assert_eq!(spinning, call == ToolState::Running, "{rows:?}");
            }
            // The background chip says it once; no separate "continuing in background" row.
            assert_eq!(
                rows.iter().any(|r| r.contains("background")),
                call != ToolState::Running,
                "{rows:?}"
            );
            assert!(!rows.iter().any(|r| r.contains("continuing in background")));
            assert!(rows.iter().any(|r| r.contains("Found the parser branch.")));
            assert!(rows.iter().any(|r| r.contains("Fixture unavailable.")));
            for width in [0, 1, 8, 24, 60] {
                assert!(
                    tool_rows(&t, width, &ctx)
                        .iter()
                        .all(|r| text::line_width(r) <= width as usize)
                );
            }
        }
    }
}

#[test]
fn outcomes_follow_the_recorded_execution_status() {
    use crate::runtime::execution::ToolStatus;
    for (status, text, is_error, want) in [
        (None, "ok", false, ToolOutcome::Ok),
        (None, "boom", true, ToolOutcome::Failed),
        (
            Some(ToolStatus::Blocked),
            "denied by the user.",
            true,
            ToolOutcome::Denied,
        ),
        (
            Some(ToolStatus::Blocked),
            "invalid tool call: x",
            true,
            ToolOutcome::Blocked,
        ),
        (
            Some(ToolStatus::Aborted),
            "interrupted",
            true,
            ToolOutcome::Cancelled,
        ),
    ] {
        let mut output = crate::runtime::tool_output::ToolOutput {
            text: text.into(),
            is_error,
            data: None,
            execution: Default::default(),
        };
        output.execution.status = status;
        assert_eq!(ToolOutcome::of(&output), want, "{text}");
    }
}

#[test]
fn hidden_counts_name_source_lines_and_failures_keep_their_tail() {
    let row = |s: &str| Line::from(s.to_owned());
    // Three source lines: one wraps to three rows.
    let lines = || {
        vec![
            vec![row("a1"), row("a2"), row("a3")],
            vec![row("b")],
            vec![row("c")],
        ]
    };
    let text = |rows: Rows| plain(&rows).join(",");
    for (limit, tail, shown, hidden) in [
        (3, false, "a1,a2,a3", 2),
        (2, false, "a1,a2", 3),
        (2, true, "b,c", 1),
        (9, true, "a1,a2,a3,b,c", 0),
        (1, true, "c", 2),
    ] {
        let (rows, n) = take_lines(lines(), limit, tail);
        assert_eq!((text(rows).as_str(), n), (shown, hidden), "{limit} {tail}");
    }
}

#[test]
fn one_hidden_line_is_shown_instead_of_a_hint() {
    let theme = ascii_theme();
    let ui = UiConfig {
        tool_output_lines: 2,
        ..UiConfig::default()
    };
    let t = settled(
        "bash",
        r#"{"command":"./x"}"#,
        "one\ntwo\nthree",
        false,
        0.2,
    );
    let rows = plain(&tool_rows(&t, 60, &ctx_for(&theme, &ui, false))).join("\n");
    assert!(
        rows.contains("three") && !rows.contains("more line"),
        "{rows}"
    );
    let t = settled("bash", r#"{"command":"./x"}"#, "1\n2\n3\n4", false, 0.2);
    let rows = plain(&tool_rows(&t, 60, &ctx_for(&theme, &ui, false))).join("\n");
    assert!(rows.contains("2 more lines"), "{rows}");
}

#[test]
fn collapsed_output_only_layouts_visible_source_lines() {
    let body = (0..10_000)
        .map(|i| format!("line {i}"))
        .collect::<Vec<_>>()
        .join("\n");
    for tail in [false, true] {
        let mut rendered = 0;
        let (rows, hidden) = output_window(&body, 3, tail, 20, |line| {
            rendered += 1;
            vec![Line::from(line.to_owned())]
        });
        assert_eq!(rows.len(), 3);
        assert_eq!(hidden, 9_997);
        assert!(
            rendered <= 5,
            "laid out {rendered} source lines for a three-row preview (tail={tail})"
        );
        assert_eq!(plain(&rows)[0], if tail { "line 9997" } else { "line 0" });
    }
}

#[test]
fn output_window_matches_eager_whole_line_selection() {
    let theme = ascii_theme();
    for body in [
        "",
        "one\ntwo\nthree",
        "long long word\na\nb",
        "a\nb\nlong long word",
        "a\n\n b",
        "中文 👩‍💻 a\nlast",
    ] {
        for width in [1, 2, 5, 12] {
            let render = |line: &str| text::wrap(vec![Line::from(edit_spans(&theme, line))], width);
            let all: Vec<Rows> = body.split('\n').map(render).collect();
            let total: usize = all.iter().map(Vec::len).sum();
            for limit in [1usize, 2, 3, 5, usize::MAX] {
                for tail in [false, true] {
                    let effective = if total == limit.saturating_add(1) {
                        total
                    } else {
                        limit
                    };
                    let expected = take_lines(all.clone(), effective, tail);
                    let actual = output_window(body, limit, tail, width, render);
                    assert_eq!(
                        actual, expected,
                        "body={body:?}, width={width}, limit={limit}, tail={tail}"
                    );
                }
            }
        }
    }
}

#[test]
fn a_single_output_line_has_a_bounded_layout_window() {
    let body = format!("head {} tail", "中文 👩‍💻 e\u{301} ".repeat(100_000));
    for tail in [false, true] {
        let mut bytes = 0;
        let (_, hidden) = output_window(&body, 3, tail, 20, |line| {
            bytes += line.len();
            text::wrap_words(line, 20)
                .into_iter()
                .map(Line::from)
                .collect()
        });
        assert!(
            bytes <= 4096,
            "laid out {bytes} bytes for one collapsed line"
        );
        assert_eq!(hidden, 1);
    }
}

#[test]
fn bounded_line_windows_preserve_graphemes_and_expansion_retains_evidence() {
    let theme = ascii_theme();
    let ui = UiConfig {
        tool_output_lines: 3,
        ..UiConfig::default()
    };
    let output = format!("HEAD {} TAIL", "中文 👩‍💻 e\u{301} ".repeat(1000));
    for tail in [false, true] {
        let window = line_window(&output, 128, tail);
        assert!(window.len() <= 128);
        let graphemes: Vec<_> = output.graphemes(true).collect();
        let expected = if tail {
            graphemes
                .into_iter()
                .rev()
                .take(window.graphemes(true).count())
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect::<String>()
        } else {
            graphemes
                .into_iter()
                .take(window.graphemes(true).count())
                .collect::<String>()
        };
        assert_eq!(window, expected);
        let t = settled("bash", r#"{"command":"./x"}"#, &output, tail, 0.2);
        let (rows, hidden) = output_rows(&t, 20, &ctx_for(&theme, &ui, false), tail);
        let shown = plain(&rows).join("\n");
        assert!(
            shown.contains(if tail { "TAIL" } else { "HEAD" }),
            "{shown}"
        );
        assert!(if tail {
            shown.contains("earlier line")
        } else {
            hidden == 1
        });
        let (full, hidden) = output_rows(&t, 20, &ctx_for(&theme, &ui, true), tail);
        let full = plain(&full).join("\n");
        assert_eq!(hidden, 0);
        assert!(full.contains("HEAD") && full.contains("TAIL"));
        assert_eq!(full.matches('中').count(), 1000);
        assert_eq!(
            t.output, output,
            "preview must not change recorded evidence"
        );
    }
    // A pathological cluster may exceed the whole preview budget; never cut it in half.
    let cluster = format!("e{}", "\u{301}".repeat(5000));
    assert!(line_window(&cluster, 128, false).is_empty());
    assert!(line_window(&cluster, 128, true).is_empty());
}

#[test]
fn numbered_diffs_bound_long_lines_without_losing_expanded_evidence() {
    let theme = ascii_theme();
    let ui = UiConfig {
        tool_output_lines: 3,
        ..UiConfig::default()
    };
    let output = format!(
        "change preview (+2 -0)\n[src/x.rs#ABCD]\n@@ -0,0 +1,2 @@\n+HEAD {} TAIL\n+LAST",
        "中文 👩‍💻 e\u{301} ".repeat(1000)
    );
    let t = settled("edit", r#"{"path":"src/x.rs"}"#, &output, false, 0.2);
    let (rows, hidden) = diff_rows(&t, 20, &ctx_for(&theme, &ui, false)).unwrap();
    assert!(rows.len() <= 3);
    assert!(hidden >= 2, "the partially shown line and LAST are hidden");
    assert!(plain(&rows).join("\n").contains("HEAD"));
    let (rows, hidden) = diff_rows(&t, 20, &ctx_for(&theme, &ui, true)).unwrap();
    let full = plain(&rows).join("\n");
    assert_eq!(hidden, 0);
    assert!(full.contains("TAIL") && full.contains("LAST"));
    assert_eq!(full.matches('中').count(), 1000);
    assert_eq!(t.output, output);
}
