//! Routing of messages typed while a turn is running.
use super::*;

const ROUTE: EnumValues = &[("steer", "Steer"), ("classify", "Classify")];

pub(super) static DECLARATIONS: &[SettingDef] = &[field!(
    "message_routing.route",
    message_routing.route,
    IN,
    "Input",
    "Busy message routing",
    "When a turn is running, steer (default) directs the message to the current task without a model call. Classify sends the message to a model to choose between steering and starting an independent worker. Failed or uncertain decisions steer. Explicit Follow-up and Independent worker choices are always deterministic.",
    Kind::Enum(ROUTE),
)];
