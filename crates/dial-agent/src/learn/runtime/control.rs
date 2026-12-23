//! Locks, operator stop and the daily compute budget shared by foreground sessions, steering and
//! background training.

use crate::config::{paths::Layout, types::Config};
use anyhow::{Context, Result, ensure};
use std::{fs::File, path::Path};

pub use crate::runtime::clock::unix_secs as now;

/// Where the learning settings live in the TUI. Every message that points to them uses this one string.
pub const SETTINGS_PATH: &str = "/improve settings";

pub fn lock_file(path: &Path) -> Result<File> {
    crate::platform::lock::open_lock(path)
}

/// Foreground sessions hold `compute.lock` shared, so any number of local-model and Laya sessions
/// run together. Only background training/maintenance takes it exclusively, and it yields first.
pub fn compute_lock(layout: &Layout) -> Result<File> {
    compute_lock_cancellable(layout, || false)?.context("compute wait cancelled")
}

/// Wait for foreground admission without trapping a protocol actor in a blocking flock.
/// Cancellation is ordinary control flow; dropping the request also clears its yield marker.
pub fn compute_lock_cancellable(
    layout: &Layout,
    cancelled: impl Fn() -> bool,
) -> Result<Option<File>> {
    let _request = super::compute::Request::foreground(&layout.user_dir)?;
    let file = lock_file(&crate::config::paths::compute_lock_file(&layout.user_dir))?;
    loop {
        if cancelled() {
            return Ok(None);
        }
        match std::fs::File::try_lock_shared(&file).map_err(std::io::Error::from) {
            Ok(()) => break,
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
            Err(error) => return Err(error.into()),
        }
    }
    super::compute::register(
        &layout.user_dir,
        "session",
        &layout.project_root,
        &layout.state_dir,
        "",
    )?;
    Ok(Some(file))
}

/// Persistent operator stop: checked between cases and inside training subprocess polling.
pub fn check_stop(config: &Config) -> Result<()> {
    super::compute::check_cancelled()?;
    ensure!(
        !config.state_dir.join("improvement.stop").try_exists()?,
        "improvement stopped by operator"
    );
    // A running background job also stops when today's compute budget is spent.
    if super::compute::background_active() {
        let at = super::resources::now();
        let elapsed = super::compute::lease_elapsed_today_secs_at(at);
        check_compute_budget_at(config, elapsed, at)?;
    }
    Ok(())
}

pub fn check_compute_budget_at(config: &Config, elapsed_secs: u64, at: u64) -> Result<()> {
    if config.improve.daily_compute_minutes == 0 {
        return Ok(());
    }
    let used =
        super::resources::used_at_checked(&config.user_dir, at)?.saturating_add(elapsed_secs);
    if super::resources::budget_left(&config.improve, used) == Some(0) {
        return Err(BudgetReached.into());
    }
    Ok(())
}

/// The daily background-compute budget ran out; the cycle ends and resumes when it is next due.
#[derive(Debug)]
pub struct BudgetReached;

impl std::fmt::Display for BudgetReached {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("daily background budget reached (improve.daily_compute_minutes for local compute, or improve.max_daily_usd for endpoint spend); the cycle pauses until tomorrow")
    }
}

impl std::error::Error for BudgetReached {}
