use super::*;

#[test]
fn cancelled_setup_can_restart_but_failure_keeps_standby_on_fallback() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path();
    let abort = Arc::new(AtomicBool::new(false));
    let cancelled = prepare_with(home, &abort, |home, flag| {
        flag.store(true, Ordering::Release);
        Ok(destination(home))
    })
    .unwrap();
    assert!(cancelled.recv().is_err());
    assert!(abort.load(Ordering::Acquire));

    let abort = Arc::new(AtomicBool::new(false));
    let ready = prepare_with(home, &abort, |home, _| Ok(destination(home))).unwrap();
    assert_eq!(ready.recv().unwrap(), destination(home));

    let failed = prepare_with(home, &abort, |_, _| anyhow::bail!("offline")).unwrap();
    assert!(failed.recv().is_err());
    let retry = prepare_with(home, &abort, |home, _| Ok(destination(home))).unwrap();
    assert!(retry.recv().is_err());
}
