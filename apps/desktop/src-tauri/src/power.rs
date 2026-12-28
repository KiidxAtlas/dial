//! Whether the computer is running on battery, so decorative motion can hold still.

#[cfg(test)]
mod tests;

/// `Some(true)` on battery, `Some(false)` on mains power, `None` when the system does not say.
#[tauri::command]
pub async fn on_battery(webview: tauri::Webview) -> Result<Option<bool>, String> {
    crate::app::main_only(&webview, "read the power source")?;
    tauri::async_runtime::spawn_blocking(probe)
        .await
        .map_err(|e| e.to_string())
}

#[cfg(target_os = "macos")]
fn probe() -> Option<bool> {
    let output = std::process::Command::new("/usr/bin/pmset")
        .args(["-g", "batt"])
        .output()
        .ok()
        .filter(|output| output.status.success())?;
    from_pmset(&String::from_utf8_lossy(&output.stdout))
}

#[cfg(target_os = "linux")]
fn probe() -> Option<bool> {
    let supplies = std::fs::read_dir("/sys/class/power_supply")
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let read = |name: &str| std::fs::read_to_string(entry.path().join(name)).ok();
            // A mouse or headset battery says nothing about the computer.
            if read("scope").is_some_and(|scope| scope.trim() == "Device") {
                return None;
            }
            Some(Supply {
                kind: read("type")?.trim().to_owned(),
                online: read("online").map(|online| online.trim() != "0"),
                discharging: read("status").is_some_and(|status| status.trim() == "Discharging"),
            })
        })
        .collect::<Vec<_>>();
    from_supplies(&supplies)
}

#[cfg(target_os = "windows")]
fn probe() -> Option<bool> {
    use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    let mut status = SYSTEM_POWER_STATUS::default();
    // SAFETY: the call only writes to the live, correctly sized struct passed to it.
    let read = unsafe { GetSystemPowerStatus(&mut status) };
    let _ = read.ok()?;
    from_ac_line(status.ACLineStatus)
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
fn probe() -> Option<bool> {
    None
}

#[cfg(any(target_os = "macos", test))]
fn from_pmset(report: &str) -> Option<bool> {
    if report.contains("'AC Power'") {
        Some(false)
    } else if report.contains("'Battery Power'") {
        Some(true)
    } else {
        None
    }
}

#[cfg(any(target_os = "linux", test))]
struct Supply {
    kind: String,
    online: Option<bool>,
    discharging: bool,
}

/// An online adapter wins; otherwise a discharging battery decides.
#[cfg(any(target_os = "linux", test))]
fn from_supplies(supplies: &[Supply]) -> Option<bool> {
    let mut adapters = supplies.iter().filter(|supply| supply.kind != "Battery");
    if adapters.any(|supply| supply.online == Some(true)) {
        return Some(false);
    }
    let mut batteries = supplies
        .iter()
        .filter(|supply| supply.kind == "Battery")
        .peekable();
    batteries.peek()?;
    Some(batteries.any(|supply| supply.discharging))
}

/// `ACLineStatus`: 0 offline, 1 online, 255 unknown.
#[cfg(any(target_os = "windows", test))]
fn from_ac_line(status: u8) -> Option<bool> {
    match status {
        0 => Some(true),
        1 => Some(false),
        _ => None,
    }
}
