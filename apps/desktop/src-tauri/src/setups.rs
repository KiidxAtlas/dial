//! Setups running now, so the user can cancel one by the id it was started with.

use std::collections::BTreeMap;
use std::sync::{
    Arc, Mutex, PoisonError,
    atomic::{AtomicBool, Ordering},
};

#[cfg(test)]
mod tests;

/// A cancelled setup that stopped by itself. The UI matches this text (`SETUP_CANCELLED`).
pub(crate) const CANCELLED: &str = "Setup stopped.";
/// A cancelled setup that had to be ended, so its own installer may have outlived it.
pub(crate) const STOPPED: &str =
    "Setup was stopped before it could clean up. An installer it started may still be running.";

static RUNNING: Mutex<BTreeMap<String, Arc<AtomicBool>>> = Mutex::new(BTreeMap::new());

/// One running setup; dropping it ends the registration.
pub(crate) struct Setup {
    id: String,
    pub(crate) cancel: Arc<AtomicBool>,
}

pub(crate) fn begin(id: &str) -> Result<Setup, String> {
    let mut running = RUNNING.lock().unwrap_or_else(PoisonError::into_inner);
    if running.contains_key(id) {
        return Err(format!("{id} is already being set up"));
    }
    let cancel = Arc::new(AtomicBool::new(false));
    running.insert(id.to_owned(), cancel.clone());
    Ok(Setup {
        id: id.to_owned(),
        cancel,
    })
}

impl Drop for Setup {
    fn drop(&mut self) {
        RUNNING
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.id);
    }
}

/// Ask setup `id` to stop; `false` when it is not running.
pub(crate) fn cancel(id: &str) -> bool {
    RUNNING
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(id)
        .map(|flag| flag.store(true, Ordering::Release))
        .is_some()
}
