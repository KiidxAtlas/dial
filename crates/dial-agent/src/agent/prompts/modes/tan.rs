//! Background-fork notices; dispatch and isolation remain in the mode runtime.

/// Fork-scoped context notice injected before the clone's request.
pub(crate) const CONTEXT_SWITCH: &str = r#"<dial-notice kind="fork">
Handle only the user request below; earlier tasks and plans belong to the parent. The parent is still editing the shared workspace. Preserve unrelated changes, flag dependencies on conflicting live edits, and stop after reporting your result.
</dial-notice>"#;

/// Parent-side notice recorded when a clone is dispatched.
pub(crate) const DISPATCH: &str = r#"<dial-notice kind="background_task_dispatched" job="{{jobId}}">
The background agent owns this tangential task and reports separately. Continue the current task, watching for shared-workspace conflicts and later user instructions.

{{work}}
</dial-notice>"#;
