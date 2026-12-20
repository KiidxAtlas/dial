use super::{NoticeKind, SessionNotice, flag, session_alerts};

fn notice(session: &str, kind: NoticeKind) -> SessionNotice {
    SessionNotice {
        session_id: session.into(),
        kind,
    }
}

#[test]
fn one_enabled_alert_per_session_prioritizes_attention() {
    use NoticeKind::*;
    let batch = || {
        vec![
            notice("a", Finished),
            notice("b", Question),
            notice("a", Question),
            notice("a", Approval),
            notice("b", Question),
            notice("c", Finished),
        ]
    };
    assert_eq!(
        session_alerts(batch(), flag(Approval) | flag(Question) | flag(Finished)),
        [
            notice("a", Approval),
            notice("b", Question),
            notice("c", Finished)
        ]
    );
    assert_eq!(
        session_alerts(batch(), flag(Question)),
        [notice("b", Question), notice("a", Question)]
    );
    assert!(session_alerts(batch(), 0).is_empty());
}
