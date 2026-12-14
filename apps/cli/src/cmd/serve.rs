//! `dial serve` (`diald`) local daemon lifecycle and status subcommand.

use anyhow::Result;
use dial::config::paths::Layout;
use dial_config::DaemonConfig;
use dial_daemon::{DaemonLockfile, DaemonServer, LockCompatibility, send_request};
use dial_protocol::{DaemonInfo, DaemonRequest, DaemonResponse, PROTOCOL_VERSION};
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
                let live = match send_request(&info.endpoint, &DaemonRequest::Status) {
                    Ok(DaemonResponse::Status(s)) => Some(s),
                    _ => None,
                };
                if json_output {
                    println!(
                        "{}",
                        json!({
                            "running": live.is_some(),
                            "stale_lockfile": live.is_none(),
                            "compatible": compatible,
                            "daemon": info,
                            "live": live,
                        })
                    );
                } else if let Some(live) = live {
                    println!(
                        "diald running (pid {}, rev {}, protocol v{}, endpoint {}, sessions {}, pools {}, compatible: {compatible})",
                        info.pid,
                        info.build_rev,
                        info.protocol_version,
                        info.endpoint.display(),
                        live.active_sessions,
                        live.active_pools
                    );
                } else {
                    println!(
                        "diald lockfile present for pid {} ({}) but daemon is not responding",
                        info.pid,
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
            let graceful = matches!(
                send_request(&info.endpoint, &DaemonRequest::Stop),
                Ok(DaemonResponse::Stopping)
            );
            if !graceful {
                let _ = lock.remove_if_owned(info.pid);
                let _ = std::fs::remove_file(&info.endpoint);
            }
            if json_output {
                println!(
                    "{}",
                    json!({ "stopped": true, "graceful": graceful, "pid": info.pid })
                );
            } else if graceful {
                println!("stopped diald (pid {})", info.pid);
            } else {
                println!("cleared stale diald lockfile for pid {}", info.pid);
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
    let server = DaemonServer::bind(info, lock)?;
    server.run(|bound| {
        println!(
            "{}",
            json!({
                "event": "daemon_ready",
                "daemon": bound,
            })
        );
    })
}
