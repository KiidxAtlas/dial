//! Goal contract kickoff shared by `/goal contract` and the `contract` RPC method.
//! The contract lives in the existing working state (`plan.update` state ops: goal, constraints,
//! deliverables), so the completion gates that already read deliverables apply; nothing here adds a new gate.

/// The turn text: the user's task verbatim, then the contract procedure.
pub(crate) fn kickoff(task: &str) -> String {
    format!(
        "{task}\n\n\
Work this as a task contract. Before changing anything:\n\
1. Record the contract with `plan` action=update, op=`state_update` (if not offered, use `tools` action=load, names:[\"todo\"] to load the shared plan owner); in \
`state`, `goal` is the task in one sentence; `constraints` lists what must not change; each \
\"done when\" condition is one deliverable with status `open`, phrased as an observable check \
(a test, command or behavior), not as a claim.\n\
2. If a condition, constraint or the deliverable itself is ambiguous in a way that changes the \
work, ask before starting instead of choosing an easier version of the task.\n\
Then do the work. Mark a deliverable `satisfied` only with evidence from a check that actually \
ran and passed. If you are blocked, stop: record what you tried and what remains with \
`plan` action=update, op=`state_patch`, mark the deliverable `blocked`, and report it. Do not guess."
    )
}

#[cfg(test)]
mod tests;
