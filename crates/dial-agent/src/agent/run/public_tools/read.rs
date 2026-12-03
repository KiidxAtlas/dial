//! Read routes retain the native file reader (including URL fetch and retained artifacts),
//! the offline inspector's `kind` selector, and the dependency reader's package scope.

use super::Route;

pub(super) const ROUTES: &[Route] = &[
    Route {
        public: "read",
        action: "file",
        owner: "read",
        owner_action: None,
    },
    Route {
        public: "read",
        action: "inspect",
        owner: "inspect",
        owner_action: None,
    },
    Route {
        public: "read",
        action: "dependency",
        owner: "dep_source",
        owner_action: None,
    },
    Route {
        public: "read",
        action: "evidence",
        owner: "evidence",
        owner_action: None,
    },
];

pub(super) fn public_parameters(route: &Route, parameters: &mut serde_json::Value) {
    if route.owner == "evidence"
        && let Some(operations) = parameters["properties"]["operation"]["enum"].as_array_mut()
    {
        // The evidence facade also holds experimental controls. Only the explicit plan
        // routes may access them; admitting the read action doesn't admit a benchmark.
        operations.retain(|op| !op.as_str().is_some_and(super::research::evidence_control));
    }
}

pub(super) fn decode_arguments(route: &Route, arguments: &serde_json::Value) -> bool {
    route.owner != "evidence"
        || arguments["action"]
            .as_str()
            .is_some_and(|op| !super::research::evidence_control(op))
}

#[cfg(test)]
mod tests;
