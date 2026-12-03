//! Explicit recovery choices; the recovery store remains the only persistence owner.
use super::Shell;
use super::input_recovery::InputReviewChoice;
use crate::app::core::App;

impl Shell {
    pub(in crate::app) fn draft_command(&mut self, app: &App, args: &str) {
        self.poll_input_recovery(app);
        if matches!(args, "" | "preview" | "restore" | "replace") {
            // Asking for the review is explicit: do not wait for the backed-off automatic retry.
            self.reopen_input_recovery();
            // The modal stops the regular checkpoint timer. Flush the composer after the
            // slash command was consumed so dismissing the preview cannot publish stale input.
            self.checkpoint_input(true);
            let preview = match self.preview_input_recovery() {
                Ok(preview) => preview,
                Err(error) => {
                    self.note("Input recovery", format!("{error:#}"));
                    return;
                }
            };
            let choice = match self.ask(
                "Review saved input",
                &preview.text(),
                &[
                    ("Keep current", 'k'),
                    ("Restore held", 'r'),
                    ("Replace reviewed input", 'p'),
                    ("Discard saved", 'd'),
                ],
            ) {
                Some(1) => InputReviewChoice::RestoreHeld,
                Some(2) => InputReviewChoice::ReplaceReviewed,
                Some(3) => InputReviewChoice::Discard,
                _ => InputReviewChoice::Keep,
            };
            let result = self.apply_input_review(preview, choice);
            match result {
                Ok(text) => self.note("Input recovery", text),
                Err(error) => self.note("Input recovery", format!("{error:#}")),
            }
            return;
        }
        self.input_recovery_command(&format!("/draft {args}"));
    }
}
