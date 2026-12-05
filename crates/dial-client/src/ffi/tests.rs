use super::*;
use dial_protocol::{CommandAvailability, CommandDuringTurn};

#[test]
fn mobile_handle_tracks_sessions_and_searches_commands() {
    let mut handle = MobileSessionHandle::new(vec![CommandDescriptor {
        name: "model".into(),
        usage: "/model".into(),
        description: "pick model".into(),
        category: "model".into(),
        aliases: vec![],
        during_turn: CommandDuringTurn::Now,
        availability: CommandAvailability::Always,
        visible: true,
        everyday: true,
        expert_workflow: false,
        cli: None,
        subcommands: vec![],
        note: None,
    }]);
    handle.open_session("t1".into(), "/repo".into(), "sess-1".into(), false);
    let snap = handle.snapshot();
    assert_eq!(snap.active_session_id.as_deref(), Some("sess-1"));
    assert!(!snap.lease_is_writer);
    assert_eq!(snap.open_tab_count, 1);
    assert_eq!(handle.search_command_names("mod", false), vec!["model"]);
}
