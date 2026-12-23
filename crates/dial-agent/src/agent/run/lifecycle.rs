//! Coordination, directory access, edit runtime, monitoring, notice bus, waiting and work wake modules
//! grouped off the top level of `agent::run`.

pub(in crate::agent) mod coordination;
pub(in crate::agent) mod directory_access;
pub(in crate::agent) mod edit_runtime;
pub(in crate::agent) mod job_ledger;
pub(in crate::agent) mod monitoring;
pub(in crate::agent) mod notice_bus;
pub(in crate::agent) mod waiting;
pub(in crate::agent) mod work_wake;
