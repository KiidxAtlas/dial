//! Host capability probing (`PlatformCapabilities`) shared by CLI/TUI, RPC, and Desktop.

pub use dial_protocol::{
    CapabilityState, CapabilityStatus, EnvironmentScope, ModelCapabilities, PlatformCapabilities,
    ResolvedCapabilities,
};
use std::env;
use std::path::{Path, PathBuf};

#[cfg(test)]
mod tests;

fn binary_on_path(name: &str) -> Option<PathBuf> {
    super::fs::system_program(name)
}

fn probe_sandbox() -> CapabilityStatus {
    match env::consts::OS {
        "macos" => {
            if Path::new("/usr/bin/sandbox-exec").is_file() {
                CapabilityStatus::available("seatbelt")
            } else {
                CapabilityStatus::degraded(
                    "seatbelt",
                    "sandbox-exec not found at /usr/bin/sandbox-exec",
                    None,
                )
            }
        }
        "linux" => {
            if binary_on_path("bwrap").is_some() {
                CapabilityStatus::available("bubblewrap")
            } else {
                CapabilityStatus::requires_setup(
                    "bubblewrap (bwrap) is not installed",
                    "Install bubblewrap (e.g. apt install bubblewrap) for OS-level command sandboxing.",
                )
            }
        }
        "windows" => CapabilityStatus::degraded(
            "job_object",
            "Windows Job Object containment does not enforce filesystem or network domain isolation",
            Some(
                "Use AppContainer or WSL/Linux bubblewrap for strict filesystem and network sandboxing."
                    .into(),
            ),
        ),
        other => CapabilityStatus::unsupported(format!("OS sandbox not supported on {other}")),
    }
}

fn probe_pty() -> CapabilityStatus {
    match env::consts::OS {
        "macos" | "linux" => CapabilityStatus::available("posix_pty"),
        "windows" => CapabilityStatus::available("conpty"),
        other => CapabilityStatus::unsupported(format!("PTY not supported on {other}")),
    }
}

fn dial_home_dir() -> Option<PathBuf> {
    env::var_os("DIAL_HOME")
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".dial")))
        .or_else(|| env::var_os("USERPROFILE").map(|home| PathBuf::from(home).join(".dial")))
}

fn managed_python_installed() -> bool {
    dial_home_dir().is_some_and(|root| root.join("python/.venv/bin/python").is_file())
}

fn managed_tool_installed(tool_id: &str, binary_name: &str) -> bool {
    let Some(root) = dial_home_dir() else {
        return false;
    };
    let tool_dir = root.join("tools").join(tool_id);
    let found =
        tool_dir.join(binary_name).is_file() || tool_dir.join("bin").join(binary_name).is_file();
    #[cfg(windows)]
    {
        if found {
            return true;
        }
        let exe = format!("{binary_name}.exe");
        tool_dir.join(&exe).is_file() || tool_dir.join("bin").join(&exe).is_file()
    }
    #[cfg(not(windows))]
    {
        found
    }
}

fn probe_local_inference() -> CapabilityStatus {
    let has_managed_llama = managed_tool_installed("llama-cpp", "llama-server");
    let has_managed_ollama = managed_tool_installed("ollama", "ollama");
    let has_managed_mlx_serve = managed_tool_installed("mlx-serve", "mlx-serve");
    match (env::consts::OS, env::consts::ARCH) {
        ("macos", arch) => {
            if binary_on_path("ollama").is_some()
                || binary_on_path("llama-server").is_some()
                || binary_on_path("mlx-serve").is_some()
                || has_managed_llama
                || has_managed_ollama
                || has_managed_mlx_serve
                || managed_python_installed()
            {
                CapabilityStatus::available(if arch == "aarch64" {
                    "metal_local"
                } else {
                    "cpu_local"
                })
            } else {
                CapabilityStatus::requires_setup(
                    "No local inference runtime detected",
                    "Run `dial setup` or install Ollama / llama-server to use local models.",
                )
            }
        }
        ("linux" | "windows", _) => {
            if binary_on_path("ollama").is_some()
                || binary_on_path("llama-server").is_some()
                || has_managed_llama
                || has_managed_ollama
            {
                CapabilityStatus::available("local_server")
            } else {
                CapabilityStatus::requires_setup(
                    "No local inference server detected on PATH",
                    "Install Ollama or configure a local OpenAI-compatible runtime in Settings -> Models.",
                )
            }
        }
        (other, _) => {
            CapabilityStatus::unsupported(format!("Local inference not configured for {other}"))
        }
    }
}

fn probe_vm_hypervisor() -> CapabilityStatus {
    match (env::consts::OS, env::consts::ARCH) {
        ("macos", "aarch64") => CapabilityStatus::available("apple_virtualization"),
        ("macos", _) => {
            if binary_on_path("qemu-system-x86_64").is_some() {
                CapabilityStatus::available("qemu")
            } else {
                CapabilityStatus::requires_setup(
                    "QEMU not installed",
                    "Install QEMU (brew install qemu) to run guest VMs.",
                )
            }
        }
        ("linux", _) => {
            if Path::new("/dev/kvm").exists() {
                CapabilityStatus::available("kvm")
            } else if binary_on_path("qemu-system-x86_64").is_some()
                || binary_on_path("qemu-system-aarch64").is_some()
            {
                CapabilityStatus::degraded(
                    "qemu_tcg",
                    "/dev/kvm unavailable; falling back to software emulation",
                    Some("Enable KVM virtualization for hardware-accelerated guest VMs.".into()),
                )
            } else {
                CapabilityStatus::requires_setup(
                    "Neither /dev/kvm nor QEMU detected",
                    "Install qemu-system and enable KVM for guest VM previews.",
                )
            }
        }
        ("windows", _) => {
            if binary_on_path("qemu-system-x86_64").is_some() {
                CapabilityStatus::available("qemu_whpx")
            } else {
                CapabilityStatus::requires_setup(
                    "QEMU not detected on PATH",
                    "Install QEMU or VMware Workstation for guest VM previews.",
                )
            }
        }
        (other, _) => {
            CapabilityStatus::unsupported(format!("VM hypervisor unsupported on {other}"))
        }
    }
}

fn probe_service_manager() -> CapabilityStatus {
    match env::consts::OS {
        "macos" => CapabilityStatus::available("launchd"),
        "linux" => {
            if binary_on_path("systemctl").is_some() {
                CapabilityStatus::available("systemd")
            } else {
                CapabilityStatus::degraded(
                    "background_process",
                    "systemd not detected; daemon runs as user background process",
                    None,
                )
            }
        }
        "windows" => CapabilityStatus::available("task_scheduler"),
        other => CapabilityStatus::unsupported(format!("Service manager unsupported on {other}")),
    }
}

fn probe_notifications() -> CapabilityStatus {
    match env::consts::OS {
        "macos" => CapabilityStatus::available("user_notifications"),
        "linux" => {
            let has_session = env::var_os("DISPLAY").is_some()
                || env::var_os("WAYLAND_DISPLAY").is_some()
                || env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some();
            if has_session
                && (binary_on_path("notify-send").is_some()
                    || env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some())
            {
                CapabilityStatus::available("dbus_notifications")
            } else {
                CapabilityStatus::degraded(
                    "none",
                    "No desktop display or D-Bus session bus detected",
                    None,
                )
            }
        }
        "windows" => CapabilityStatus::available("winrt_notifications"),
        other => CapabilityStatus::unsupported(format!("Notifications unsupported on {other}")),
    }
}

fn probe_learn_plugin(plugin_dirs: &[PathBuf]) -> CapabilityStatus {
    // Match `PluginPaths` precedence: explicit `$DIAL_HOME/plugins/` directories win over `PATH`.
    for dir in plugin_dirs {
        let candidate = dir.join("dial-learn");
        if candidate.is_file() {
            return CapabilityStatus::available(candidate.display().to_string());
        }
        #[cfg(windows)]
        {
            let exe = dir.join("dial-learn.exe");
            if exe.is_file() {
                return CapabilityStatus::available(exe.display().to_string());
            }
        }
    }
    if let Some(found) = binary_on_path("dial-learn") {
        return CapabilityStatus::available(found.display().to_string());
    }
    CapabilityStatus::requires_setup(
        "Optional external dial-learn plugin not installed",
        "Install dial-learn (KiidxAtlas/dial-learn) on PATH or in $DIAL_HOME/plugins/ to enable LoRA/steering/weight workflows.",
    )
}

/// Probes host capabilities from the engine's perspective. Desktop shells can overlay
/// `webview_capture` and native desktop notification permission state on top of this snapshot.
pub fn probe() -> PlatformCapabilities {
    let mut plugin_dirs = Vec::new();
    if let Some(dial_home) = dial_home_dir() {
        plugin_dirs.push(dial_home.join("plugins"));
    }
    PlatformCapabilities {
        os: env::consts::OS.to_owned(),
        arch: env::consts::ARCH.to_owned(),
        sandbox: probe_sandbox(),
        pty: probe_pty(),
        local_inference: probe_local_inference(),
        webview_capture: CapabilityStatus::requires_setup(
            "Managed by Dial Desktop host shell",
            "Open Dial Desktop to capture embedded WebView panels.",
        ),
        vm_hypervisor: probe_vm_hypervisor(),
        service_manager: probe_service_manager(),
        notifications: probe_notifications(),
        learn: probe_learn_plugin(&plugin_dirs),
    }
}

/// Resolve capabilities for an explicit execution scope.
///
/// Only `EnvironmentScope::Host` attaches host platform probes automatically. Non-host scopes
/// (`Sandbox`, `Container`, `Remote`, `GuestVm`, `Worker`) keep platform and unprobed runtimes
/// unknown until explicitly established in that target environment.
pub fn resolve(
    scope: dial_protocol::EnvironmentScope,
    model: Option<dial_protocol::ModelCapabilities>,
    runtimes: std::collections::BTreeMap<String, CapabilityStatus>,
) -> dial_protocol::ResolvedCapabilities {
    let platform = matches!(scope, dial_protocol::EnvironmentScope::Host).then(probe);
    dial_protocol::ResolvedCapabilities {
        scope,
        model,
        runtimes,
        platform,
    }
}
