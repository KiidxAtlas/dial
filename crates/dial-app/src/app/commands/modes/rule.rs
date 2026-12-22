//! `/rule <complaint>`: author a stream rule from a complaint, check it against this session,
//! and save it to the project or user rules directory.

use crate::agent::Agent;
use crate::agent::modes::rule_author::Evaluation;
use crate::app::{App, Shell, Step};
use crate::ui::input::read;
use crate::ui::{text, theme::Tok};
use anyhow::Result;
use crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers};
use ratatui::text::{Line, Span};

const TITLE: &str = "Rule";
const CHOICE_PROJECT: usize = 0;
const CHOICE_GLOBAL: usize = 1;
const CHOICE_AMEND: usize = 2;

pub(super) fn run(shell: &mut Shell, app: &App, agent: &mut Agent<'_>, args: &str) -> Result<Step> {
    let complaint = args.trim();
    if complaint.is_empty() {
        shell.note(TITLE, "Usage: /rule <complaint>");
        return Ok(Step::Done);
    }
    if !shell.wait_compute(app)? {
        return Ok(Step::Done);
    }

    let mut amendment = None;
    loop {
        let (candidate, matched) = match agent.rule_draft(complaint, amendment) {
            Ok(Evaluation::Matched(candidate)) => (candidate, true),
            Ok(Evaluation::Unmatched(candidate)) => (candidate, false),
            Ok(Evaluation::Invalid(reason)) => {
                shell.note(TITLE, reason);
                return Ok(Step::Done);
            }
            Err(error) => {
                shell.note(TITLE, format!("{error:#}"));
                return Ok(Step::Done);
            }
        };
        let global = match save_choice(shell, &candidate.name, matched) {
            Some(CHOICE_PROJECT) => false,
            Some(CHOICE_GLOBAL) => true,
            Some(CHOICE_AMEND) => {
                let Some(text) = read_amendment(shell, "Amend stream rule") else {
                    return Ok(Step::Done);
                };
                amendment = Some((candidate, text));
                continue;
            }
            _ => return Ok(Step::Done),
        };

        let target = agent.rule_target(&candidate.name, global)?;
        let overwrite = if target.exists() {
            let body = format!("{} already exists. Overwrite it?", target.display());
            if shell.ask(
                "Overwrite stream rule?",
                &body,
                &[("Overwrite", 'o'), ("Cancel", 'c')],
            ) != Some(0)
            {
                return Ok(Step::Done);
            }
            true
        } else {
            false
        };

        match agent.rule_save(&candidate, global, overwrite) {
            Ok(saved) => {
                let mut message = format!(
                    "Saved stream rule `{}` to {}.",
                    candidate.name,
                    saved.path.display()
                );
                if !saved.active {
                    message.push_str(
                        " Portable rules are disabled, so it loads once they are enabled.",
                    );
                }
                shell.note(TITLE, message);
            }
            Err(error) => shell.note(TITLE, format!("{error:#}")),
        }
        return Ok(Step::Done);
    }
}

fn save_choice(shell: &mut Shell, name: &str, matched: bool) -> Option<usize> {
    if !matched {
        match shell.ask(
            "Validation",
            "Couldn't confirm this rule matches the conversation. Save anyway?",
            &[("Save anyway", 'y'), ("Amend", 'a'), ("Cancel", 'c')],
        ) {
            Some(0) => {}
            Some(1) => return Some(CHOICE_AMEND),
            _ => return None,
        }
    }
    shell.ask(
        "Save stream rule where?",
        name,
        &[
            ("This project (.dial/rules)", 'p'),
            ("Global — all projects", 'g'),
            ("Amend stream rule", 'a'),
            ("Cancel", 'c'),
        ],
    )
}

/// Single-line editor for amendment text. Enter submits, Esc or Ctrl-C cancels.
pub(in crate::app) fn read_amendment(shell: &mut Shell, title: &str) -> Option<String> {
    let mut editor = crate::ui::editor::Editor::default();
    let prompt = format!("{title} (Enter sends, Esc cancels)");
    let mut answer = None;
    loop {
        let (width, _) = shell.term.size();
        let theme = shell.themes.current();
        let rows = vec![
            Line::from(Span::styled(
                text::clip(&prompt, width as usize),
                theme.fg(Tok::Warning),
            )),
            Line::from(text::clip(&text::one_line(&editor.text), width as usize)),
        ];
        if shell.paint(Some(rows)).is_err() {
            break;
        }
        match read() {
            Ok(Event::Key(key)) if key.kind != KeyEventKind::Release => match key.code {
                KeyCode::Enter => {
                    if !editor.text.trim().is_empty() {
                        answer = Some(editor.text);
                        break;
                    }
                }
                KeyCode::Esc => break,
                KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => break,
                _ => {
                    editor.key_with(key, &shell.keys);
                }
            },
            Ok(Event::Paste(value)) => editor.insert(&text::one_line(&value)),
            Ok(Event::Resize(..)) => shell.term.on_resize(),
            Ok(_) => {}
            Err(_) => break,
        }
    }
    answer
}
