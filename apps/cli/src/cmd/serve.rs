//! `dial serve` (`diald`) local daemon lifecycle and status subcommand.

use anyhow::Result;
use dial::config::paths::Layout;
use dial_config::DaemonConfig;
use dial_daemon::{DaemonLockfile, LockCompatibility};
use dial_protocol::{DaemonInfo, PROTOCOL_VERSION};
use serde_json::json;
use std::time::{SystemTime, UNIX_EPOCH};

pub(crate) fn run(
    layout: &Layout,
    idle_timeout: Option<u64>,
    status: bool,
    stop: bool,
    json_output: bool,
) -> Result<()> {
    let lock = DaemonLockfile::for_dial_home(&layout.user_dir);
    let current_rev = dial_build_info::build_info::REVISION;

    if status {
        match lock.read()? {
            Some(info) => {
                let compat =
                    DaemonLockfile::check_compatibility(&info, current_rev, PROTOCOL_VERSION);
                let compatible = compat == LockCompatibility::Compatible;
                if json_output {
                    println!(
                        "{}",
                        json!({
                            "running": true,
                            "compatible": compatible,
                            "daemon": info,
                        })
                    );
                } else {
                    println!(
                        "diald running (pid {}, rev {}, protocol v{}, endpoint {}, compatible: {compatible})",
                        info.pid,
                        info.build_rev,
                        info.protocol_version,
                        info.endpoint.display()
                    );
                }
            }
            None => {
                if json_output {
                    println!("{}", json!({ "running": false }));
                } else {
                    println!("diald is not running");
                }
            }
        }
        return Ok(());
    }

    if stop {
        if let Some(info) = lock.read()? {
            let _ = lock.remove_if_owned(info.pid);
            if json_output {
                println!("{}", json!({ "stopped": true, "pid": info.pid }));
            } else {
                println!("cleared diald lockfile for pid {}", info.pid);
            }
        } else if json_output {
            println!("{}", json!({ "stopped": false }));
        } else {
            println!("diald is not running");
        }
        return Ok(());
    }

    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let endpoint = DaemonConfig::default_socket_path(&layout.user_dir);
    let info = DaemonInfo {
        pid: std::process::id(),
        build_rev: current_rev.to_owned(),
        protocol_version: PROTOCOL_VERSION,
        endpoint,
        started_at_epoch: now,
        idle_timeout_secs: idle_timeout.unwrap_or(DaemonConfig::default().idle_timeout_secs),
    };
    lock.write_atomic(&info)?;
    println!(
        "{}",
        json!({
            "event": "daemon_ready",
            "daemon": info,
        })
    );
    let _ = lock.remove_if_owned(info.pid);
    Ok(())
}
