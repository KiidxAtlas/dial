//! Offline startup for the default Omni route. Explicit endpoints remain externally managed.
use super::*;
use std::{
    net::{SocketAddr, TcpStream},
    path::Path,
    process::{Child, Command, Stdio},
    sync::{Mutex, Weak},
    time::{Duration, Instant},
};

pub const MODEL_ARGS: [&str; 3] = ["-hf", "LiquidAI/d1-Omni-2B-GGUF:Q8_0", "--mmproj-auto"];

/// Dial's chat runtime can predate System One. Prefer the documented system
/// installation for Omni only, unless the user explicitly chose a binary.
pub fn server() -> Result<std::path::PathBuf> {
    use crate::llm::local_format;
    if std::env::var_os("DIAL_LLAMA_SERVER").is_none_or(|s| s.is_empty()) {
        let name = format!("llama-server{}", std::env::consts::EXE_SUFFIX);
        if let Some(path) = local_format::find_server_on_path(&name).filter(|p| p.is_absolute()) {
            return Ok(path);
        }
    }
    local_format::llama_server().filter(|p| p.is_absolute()).context(
        "Install recent llama.cpp with System One support or set DIAL_LLAMA_SERVER to its absolute path",
    )
}

pub fn llama(path: &Path) -> Command {
    let mut command = Command::new(path);
    // Do not inherit another server's model overrides, tools, RPC destinations or prompt logs.
    for (key, _) in std::env::vars_os() {
        if key
            .to_string_lossy()
            .to_ascii_uppercase()
            .starts_with("LLAMA_ARG_")
        {
            command.env_remove(key);
        }
    }
    command
}

pub fn server_command(server: &Path, endpoint: &str, user_dir: &Path) -> Result<Command> {
    let addr = endpoint
        .trim_start_matches("http://")
        .parse::<SocketAddr>()?;
    ensure!(addr.ip().is_loopback(), "Omni requires loopback");
    let mut command = llama(server);
    // System One needs an entire question (including media) in one physical batch.
    let dir = crate::config::paths::models_dir(user_dir).join(omni::MODEL);
    let model = dir.join("d1-Omni-2B-Q8_0.gguf");
    let projector = dir.join("mmproj-d1-Omni-2B-Q8_0.gguf");
    if model.is_file() && projector.is_file() {
        command.arg("-m").arg(model).arg("--mmproj").arg(projector);
    } else {
        command.args(MODEL_ARGS);
    }
    command.args([
        "--no-webui",
        "--cors-origins",
        endpoint,
        "--offline",
        "--sleep-idle-seconds",
        "120",
        "--alias",
        omni::MODEL,
        "-c",
        "8192",
        "-b",
        "8192",
        "-ub",
        "8192",
        "--parallel",
        "1",
        "--host",
        &addr.ip().to_string(),
        "--port",
        &addr.port().to_string(),
    ]);
    Ok(command)
}

struct Owned(Child);
impl Drop for Owned {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

// Keep the child only while a session uses it. Never adopt an external process.
#[derive(Default)]
pub struct Runtime(Mutex<Option<Arc<Owned>>>);
static SHARED: Mutex<Weak<Owned>> = Mutex::new(Weak::new());

pub fn managed(config: &Config) -> bool {
    selected(config)
        && config
            .role_selection("decision")
            .is_some_and(|s| s.base_url.is_none())
}

pub(super) fn verify_default(cancel: &Arc<AtomicBool>) -> Result<()> {
    let mut response = crate::llm::agent_with(2, false, Some(cancel.clone()), None)
        .get(format!("{}/v1/models", omni::DEFAULT_ENDPOINT))
        .call()?;
    let body = response
        .body_mut()
        .with_config()
        .limit(65536)
        .read_to_string()?;
    let models: Value = serde_json::from_str(&body)?;
    ensure!(
        models["data"][0]["id"] == omni::MODEL,
        "unexpected local model"
    );
    Ok(())
}

impl Runtime {
    /// Called outside the short inference budget, on a heartbeat-enabled worker.
    pub fn prepare(&self, config: &Config, cancel: &Arc<AtomicBool>) -> Result<()> {
        if !managed(config) {
            return Ok(());
        }
        let endpoint = endpoint(config)?;
        let addr: SocketAddr = endpoint.trim_start_matches("http://").parse()?;
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut shared = loop {
            ensure!(!cancel.load(Ordering::SeqCst), "cancelled");
            if let Ok(lock) = SHARED.try_lock() {
                break lock;
            }
            ensure!(Instant::now() < deadline, "Omni startup busy");
            std::thread::sleep(Duration::from_millis(80));
        };
        let mut lease = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if TcpStream::connect_timeout(&addr, Duration::from_millis(150)).is_ok() {
            *lease = shared.upgrade();
            return Ok(());
        }
        *lease = None;
        let server = server()?;
        let mut cmd = server_command(&server, &endpoint, &config.user_dir)?;
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
        }
        ensure!(!cancel.load(Ordering::SeqCst), "cancelled");
        let mut child = Owned(
            cmd.current_dir(&config.user_dir)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .context("could not launch llama-server")?,
        );
        loop {
            ensure!(!cancel.load(Ordering::SeqCst), "cancelled");
            ensure!(
                child.0.try_wait()?.is_none(),
                "llama-server exited; run dial omni install and check port 8080"
            );
            if verify_default(cancel).is_ok() {
                let child = Arc::new(child);
                *shared = Arc::downgrade(&child);
                *lease = Some(child);
                return Ok(());
            }
            ensure!(Instant::now() < deadline, "Omni startup timed out");
            std::thread::sleep(Duration::from_millis(150));
        }
    }
}
