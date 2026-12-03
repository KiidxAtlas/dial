//! Research snapshots and benchmark controls retain their existing registry owners. An evidence
//! facade can supply both a read route and these explicit controls; they are never evidence ops.

use super::Route;

const fn control(action: &'static str, owner: &'static str, operation: &'static str) -> Route {
    Route {
        public: "plan",
        action,
        owner,
        owner_action: Some(("action", operation)),
    }
}

macro_rules! controls {
    ($($action:literal => $owner:literal, $operation:literal);+ $(;)?) => {
        &[$(control($action, "evidence", $action), control($action, $owner, $operation)),+]
    };
}

pub(super) const ROUTES: &[Route] = controls![
    "research_create" => "research", "create";
    "research_update" => "research", "update";
    "research_resume" => "research", "resume";
    "experiment_init" => "autoresearch", "init";
    "experiment_run" => "autoresearch", "run";
    "experiment_log" => "autoresearch", "log";
    "experiment_notes" => "autoresearch", "notes";
    "experiment_status" => "autoresearch", "status";
];

pub(super) fn evidence_control(operation: &str) -> bool {
    ROUTES
        .iter()
        .any(|route| route.owner == "evidence" && route.action == operation)
}

pub(super) fn schema_owner(route: &Route) -> Option<&'static str> {
    (route.owner == "evidence" && route.public == "plan")
        .then(|| {
            ROUTES
                .iter()
                .find(|member| member.owner != "evidence" && member.action == route.action)
                .map(|member| member.owner)
        })
        .flatten()
}

#[cfg(test)]
mod tests;
