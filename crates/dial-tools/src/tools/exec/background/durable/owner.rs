use super::super::{Background, MAX_COMMAND, Table, lock};
use super::valid_name;
use crate::platform::{fs as private_fs, procinfo::ProcId};
use crate::tools::exec::sandbox::Policy;
use crate::tools::{ToolOutput, Workspace, opt_bool, opt_str, opt_u64, present, req_str};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
#[cfg(unix)]
use std::os::unix::{
    fs::{DirBuilderExt, FileTypeExt, OpenOptionsExt, PermissionsExt},
    net::{UnixListener, UnixStream},
    process::CommandExt,
};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const MAX_WIRE: u64 = 512 * 1024;
const MAX_LIFETIME: u64 = 86400;
const MAX_JOBS: usize = 8;

/// The owner's control endpoint in the private job directory. Unix: a mode-0600 socket.
/// Windows: a loopback TCP port and a random token in an owner-only record; a connection must
/// present the token first, so control authority remains reading the private directory.
#[cfg(unix)]
const CONTROL: &str = "control.sock";
#[cfg(windows)]
const CONTROL: &str = "control.json";
#[cfg(unix)]
type Stream = UnixStream;
#[cfg(windows)]
type Stream = std::net::TcpStream;
#[cfg(windows)]
const TOKEN_LEN: usize = 64;

#[cfg(windows)]
#[derive(Serialize, Deserialize)]
struct Endpoint {
    port: u16,
    token: String,
}

#[cfg(unix)]
fn connect(directory: &Path) -> Result<Stream> {
    let path = directory.join(CONTROL);
    let metadata = fs::symlink_metadata(&path)?;
    ensure!(
        metadata.file_type().is_socket(),
        "unsafe durable control endpoint"
    );
    Ok(UnixStream::connect(path)?)
}

#[cfg(windows)]
fn connect(directory: &Path) -> Result<Stream> {
    let endpoint: Endpoint = read_json(&directory.join(CONTROL))?;
    ensure!(
        endpoint.token.len() == TOKEN_LEN,
        "invalid durable control endpoint"
    );
    let address = std::net::SocketAddr::from(([127, 0, 0, 1], endpoint.port));
    let mut stream = Stream::connect_timeout(&address, Duration::from_secs(3))?;
    stream.set_write_timeout(Some(Duration::from_secs(3)))?;
    stream.write_all(endpoint.token.as_bytes())?;
    Ok(stream)
}

/// The owner's listening side of [`CONTROL`].
struct Control {
    #[cfg(unix)]
    listener: UnixListener,
    #[cfg(windows)]
    listener: std::net::TcpListener,
    #[cfg(windows)]
    token: String,
}

impl Control {
    #[cfg(unix)]
    fn bind(directory: &Path) -> Result<Self> {
        let listener = UnixListener::bind(directory.join(CONTROL))?;
        fs::set_permissions(directory.join(CONTROL), fs::Permissions::from_mode(0o600))?;
        listener.set_nonblocking(true)?;
        Ok(Self { listener })
    }

    #[cfg(windows)]
    fn bind(directory: &Path) -> Result<Self> {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0))?;
        listener.set_nonblocking(true)?;
        let token = crate::hex(&rand::random::<[u8; TOKEN_LEN / 2]>());
        publish(
            &directory.join(CONTROL),
            &Endpoint {
                port: listener.local_addr()?.port(),
                token: token.clone(),
            },
        )?;
        Ok(Self { listener, token })
    }

    /// The next waiting connection; Windows drops one that does not present the token.
    fn accept(&self) -> Result<Option<Stream>> {
        let stream = match self.listener.accept() {
            Ok((stream, _)) => stream,
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        // An accepted socket can inherit the listener's non-blocking mode.
        stream.set_nonblocking(false)?;
        stream.set_read_timeout(Some(Duration::from_millis(500)))?;
        stream.set_write_timeout(Some(Duration::from_millis(500)))?;
        #[cfg(windows)]
        {
            let mut presented = [0u8; TOKEN_LEN];
            let matches = (&stream).read_exact(&mut presented).is_ok()
                && presented
                    .iter()
                    .zip(self.token.as_bytes())
                    .fold(0u8, |diff, (a, b)| diff | (a ^ b))
                    == 0;
            if !matches {
                return Ok(None);
            }
        }
        Ok(Some(stream))
    }
}

#[derive(Serialize, Deserialize)]
struct Launch {
    directory: PathBuf,
    root: PathBuf,
    roots: Vec<PathBuf>,
    strict: bool,
    deny: Vec<PathBuf>,
    writes: Vec<PathBuf>,
    network: bool,
    #[serde(default)]
    serial_ports: bool,
    #[serde(default)]
    network_rules: Option<crate::tools::exec::sandbox::netproxy::NetworkRules>,
    unsandboxed: bool,
    backend: crate::config::types::ShellBackend,
    cargo_session: Option<String>,
    artifacts: Option<PathBuf>,
    args: Value,
    lifetime: u64,
}

#[derive(Serialize, Deserialize)]
struct Record {
    owner: ProcId,
    root: PathBuf,
    #[serde(default)]
    lifetime_secs: Option<u64>,
}

// Older owners published a boolean here. It still marks readiness for the original tool
// protocol, but only a matching typed record supports guarded controller administration.
#[derive(Serialize, Deserialize)]
struct Ready {
    owner: ProcId,
    token: String,
}

impl Ready {
    fn pin(&self) -> String {
        dial_core::sha256_hex(self.token.as_bytes())[..32].to_owned()
    }
}

#[derive(Serialize, Deserialize)]
struct Reply {
    text: String,
    is_error: bool,
    data: Option<Value>,
    execution: crate::runtime::execution::Execution,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    stop_requested: Option<bool>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    admin_reply: bool,
}
impl From<ToolOutput> for Reply {
    fn from(output: ToolOutput) -> Self {
        Self {
            text: output.text,
            is_error: output.is_error,
            data: output.data,
            execution: output.execution,
            stop_requested: None,
            admin_reply: false,
        }
    }
}
impl From<Reply> for ToolOutput {
    fn from(reply: Reply) -> Self {
        Self {
            text: reply.text,
            is_error: reply.is_error,
            data: reply.data,
            execution: reply.execution,
        }
    }
}

fn private_dir(path: &Path) -> Result<()> {
    let directory = private_fs::open_dir_nofollow(path)?;
    ensure!(
        private_fs::owned_by_current_user(&directory)? && private_fs::is_owner_only(&directory)?,
        "control directory must be owned by this user and private to them"
    );
    Ok(())
}

/// Create one owner-only directory; fails if it already exists.
fn make_dir(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    return fs::DirBuilder::new().mode(0o700).create(path);
    #[cfg(windows)]
    {
        fs::create_dir(path)?;
        private_fs::set_owner_only(path)
    }
}

fn create_dir(path: &Path) -> Result<()> {
    match make_dir(path) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error.into()),
    }
    private_dir(path)
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    Ok(serde_json::from_reader(open_record(path)?.take(MAX_WIRE))?)
}

fn open_record(path: &Path) -> Result<fs::File> {
    let file = private_fs::open_nofollow_nonblocking(OpenOptions::new().read(true), path)?;
    ensure!(
        file.metadata()?.is_file()
            && private_fs::owned_by_current_user(&file)?
            && private_fs::is_owner_only(&file)?,
        "unsafe control record"
    );
    Ok(file)
}

fn publish(path: &Path, value: &impl Serialize) -> Result<()> {
    let mut temp = tempfile::NamedTempFile::new_in(path.parent().context("record parent")?)?;
    #[cfg(unix)]
    temp.as_file()
        .set_permissions(fs::Permissions::from_mode(0o600))?;
    #[cfg(windows)]
    private_fs::set_owner_only_file(temp.as_file())?;
    serde_json::to_writer(&mut temp, value)?;
    crate::platform::fs::sync_file(temp.as_file())?;
    temp.persist(path).map_err(|error| error.error)?;
    Ok(())
}

fn registry(ws: &Workspace) -> Result<PathBuf> {
    let home = crate::config::paths::user_dir()?;
    // Do not create or relax the user's existing state directory permissions.
    if !home.exists() {
        fs::create_dir_all(&home)?;
        private_fs::set_owner_only(&home)?;
    }
    private_dir(&home)?;
    let jobs = crate::config::paths::background_jobs_dir(&home);
    create_dir(&jobs)?;
    let project = project_registry(&jobs, &ws.root);
    create_dir(&project)?;
    Ok(project)
}

fn project_registry(jobs: &Path, root: &Path) -> PathBuf {
    let hash = dial_core::sha256_hex(root.as_os_str().as_encoded_bytes());
    jobs.join(&hash[..24])
}

fn existing_registry(home: &Path, root: &Path) -> Result<Option<PathBuf>> {
    let jobs = crate::config::paths::background_jobs_dir(home);
    let project = project_registry(&jobs, root);
    for dir in [home, jobs.as_path(), project.as_path()] {
        match fs::symlink_metadata(dir) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            other => {
                other?;
                private_dir(dir)?;
            }
        }
    }
    Ok(Some(project))
}

pub(super) fn discover(home: &Path, root: &Path) -> Result<Vec<super::Discovery>> {
    let Some(project) = existing_registry(home, root)? else {
        return Ok(Vec::new());
    };
    let mut rows = Vec::new();
    for dir in job_dirs(&project)? {
        let Some(name) = dir
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|n| valid_name(n))
        else {
            continue;
        };
        let record = read_json::<Record>(&dir.join("owner.json")).ok();
        if record.as_ref().is_some_and(|r| r.root != root) {
            continue;
        }
        let mut pin = None;
        let status = match &record {
            None => "Owner unknown",
            Some(_) if optional_record(&dir.join("finished.json"))?.is_some() => {
                "Final record available"
            }
            Some(r) if r.owner.alive() => {
                pin = ready(&dir, r.owner).ok().map(|ready| ready.pin());
                "Owner active"
            }
            Some(_) => "Owner unavailable",
        };
        rows.push(super::Discovery {
            name: name.to_owned(),
            status,
            lifetime_secs: record.and_then(|r| r.lifetime_secs),
            pin,
        });
    }
    Ok(rows)
}

fn name(args: &Value) -> Result<&str> {
    let name = req_str(args, "name").map_err(anyhow::Error::msg)?;
    ensure!(
        valid_name(name),
        "name must be 1..32 letters, digits, - _ or . (not . or ..)"
    );
    Ok(name)
}

fn ready(directory: &Path, owner: ProcId) -> Result<Ready> {
    let ready: Ready = read_json(&directory.join("ready.json"))
        .context("owner does not support guarded administration or is not ready")?;
    ensure!(
        ready.owner == owner
            && ready.token.len() == 64
            && ready.token.bytes().all(|b| b.is_ascii_hexdigit()),
        "owner readiness identity does not match"
    );
    Ok(ready)
}

fn optional_record(path: &Path) -> Result<Option<fs::File>> {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        other => {
            ensure!(other?.file_type().is_file(), "unsafe durable final record");
            Ok(Some(open_record(path)?))
        }
    }
}

fn final_reply(directory: &Path) -> Result<Option<Reply>> {
    optional_record(&directory.join("finished.json"))?
        .map(|file| serde_json::from_reader(file.take(MAX_WIRE)).map_err(Into::into))
        .transpose()
}

fn admin_target(home: &Path, root: &Path, name: &str) -> Result<(PathBuf, Record)> {
    ensure!(valid_name(name), "expected an exact durable job name");
    let dir = existing_registry(home, root)?
        .context("no durable jobs in this project")?
        .join(name);
    private_dir(&dir)?;
    let record: Record = read_json(&dir.join("owner.json"))?;
    ensure!(record.root == root, "job belongs to another workspace");
    Ok((dir, record))
}

pub(super) fn admin_log(home: &Path, root: &Path, name: &str) -> Result<super::JobLog> {
    let (dir, record) = admin_target(home, root, name)?;
    let (reply, final_observation) = match final_reply(&dir)? {
        Some(reply) => (reply, true),
        None => {
            let live = (|| {
                let ready = ready(&dir, record.owner)?;
                admin_exchange(&dir, &record, &ready, "admin_log")
            })();
            match live {
                Ok(reply) => (reply, false),
                Err(error) => (final_reply(&dir)?.ok_or(error)?, true),
            }
        }
    };
    Ok(super::JobLog {
        text: reply.text,
        final_observation,
        is_error: reply.is_error,
    })
}

pub(super) fn settlement(home: &Path, root: &Path, name: &str) -> Result<super::Settlement> {
    use super::Settlement;
    ensure!(valid_name(name), "expected an exact durable job name");
    let Some(project) = existing_registry(home, root)? else {
        return Ok(Settlement::Gone);
    };
    if matches!(fs::symlink_metadata(project.join(name)), Err(error) if error.kind() == std::io::ErrorKind::NotFound)
    {
        return Ok(Settlement::Gone);
    }
    let (dir, record) = admin_target(home, root, name)?;
    // Sampled before the final record: an owner publishes it and only then exits.
    let alive = record.owner.alive();
    Ok(match final_reply(&dir)? {
        Some(reply) => Settlement::Final(super::JobLog {
            text: reply.text,
            final_observation: true,
            is_error: reply.is_error,
        }),
        None if alive => Settlement::Running,
        None => Settlement::Lost,
    })
}

pub(super) fn admin_stop(home: &Path, root: &Path, name: &str, pin: &str) -> Result<bool> {
    let (dir, record) = admin_target(home, root, name)?;
    ensure!(
        final_reply(&dir)?.is_none(),
        "job already has a final observation; nothing was stopped"
    );
    let ready = ready(&dir, record.owner)?;
    ensure!(
        ready.pin() == pin,
        "durable job identity changed; list the jobs again before stopping"
    );
    let reply = admin_exchange(&dir, &record, &ready, "admin_stop")?;
    reply.stop_requested.context(
        "owner did not confirm the stop request; inspect the job log, do not retry automatically",
    )
}

fn admin_exchange(directory: &Path, record: &Record, ready: &Ready, action: &str) -> Result<Reply> {
    ensure!(
        record.owner.alive(),
        "owner interrupted or identity unverifiable; no command was restarted"
    );
    let mut stream = connect(directory)?;
    stream.set_read_timeout(Some(Duration::from_secs(3)))?;
    stream.set_write_timeout(Some(Duration::from_secs(3)))?;
    ensure!(
        record.owner.alive(),
        "owner identity changed while connecting"
    );
    let reply = (|| -> Result<Reply> {
        serde_json::to_writer(&mut stream, &json!({"action":action,"token":ready.token}))?;
        stream.shutdown(std::net::Shutdown::Write)?;
        Ok(serde_json::from_reader(stream.take(MAX_WIRE))?)
    })()
    .context(
        "owner acknowledgement unavailable; inspect the job log, do not retry automatically",
    )?;
    ensure!(reply.admin_reply, "owner refused the guarded request");
    Ok(reply)
}

/// Retained job names with their state, so a full registry can say which record to forget.
fn retained_summary(dirs: &[PathBuf]) -> String {
    dirs.iter()
        .map(|dir| {
            let name = dir
                .file_name()
                .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
            let state = if dir.join("finished.json").exists() {
                "finished"
            } else {
                "live"
            };
            format!("{name} ({state})")
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn job_dirs(registry: &Path) -> Result<Vec<PathBuf>> {
    let mut dirs = Vec::new();
    for entry in fs::read_dir(registry)? {
        let entry = entry?;
        if entry.file_name() == ".lock" {
            continue;
        }
        ensure!(
            dirs.len() < MAX_JOBS,
            "durable job registry exceeds its limit"
        );
        private_dir(&entry.path())?;
        dirs.push(entry.path());
    }
    dirs.sort();
    Ok(dirs)
}

struct AdmissionLock(std::fs::File);

impl Drop for AdmissionLock {
    fn drop(&mut self) {
        // Explicit unlock releases inherited flock descriptions too: another test/controller
        // can fork concurrently before close-on-exec takes effect in its child.
        let _ = std::fs::File::unlock(&self.0);
    }
}

fn confirmed_dead(owner: ProcId) -> bool {
    if let Some(current) = ProcId::of(owner.pid) {
        return current != owner;
    }
    #[cfg(unix)]
    {
        // Unlike an unreadable start identity, ESRCH confirms there is no process at this PID.
        // SAFETY: signal zero only probes existence; it never delivers a signal.
        (unsafe { libc::kill(owner.pid, 0) }) < 0
            && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
    }
    // The owner runs as this user, so its process object opens unless it is gone.
    #[cfg(windows)]
    {
        !owner.same_process()
    }
}

fn forget(directory: &Path) -> Result<()> {
    for file in [
        "owner.json",
        "ready.json",
        "finished.json",
        COLLECTED,
        CONTROL,
    ] {
        let path = directory.join(file);
        if path.exists() {
            fs::remove_file(path)?;
        }
    }
    fs::remove_dir(directory)?;
    Ok(())
}

/// Marks a finished job whose final result a controller has read, so admission may reclaim it.
const COLLECTED: &str = "collected";

/// Forget the longest-finished successful job whose result was already read. Unread results and
/// failures are kept until explicitly forgotten.
fn reclaim_collected(dirs: &mut Vec<PathBuf>) -> Result<()> {
    let oldest = dirs
        .iter()
        .enumerate()
        .filter(|(_, dir)| {
            dir.join(COLLECTED).exists()
                && final_reply(dir).is_ok_and(|reply| reply.is_some_and(|reply| !reply.is_error))
        })
        .filter(|(_, dir)| {
            read_json::<Record>(&dir.join("owner.json"))
                .is_ok_and(|record| confirmed_dead(record.owner))
        })
        .filter_map(|(i, dir)| {
            let finished = fs::metadata(dir.join("finished.json")).ok()?;
            Some((finished.modified().ok()?, i))
        })
        .min();
    if let Some((_, i)) = oldest {
        forget(&dirs.remove(i))?;
    }
    Ok(())
}

fn request(directory: &Path, ws: &Workspace, args: &Value) -> Result<ToolOutput> {
    // Sampled before the exchange: only a reply to an already finished job is surely final.
    let finished = directory.join("finished.json").exists();
    let mut output = request_inner(directory, ws, args)?;
    if finished && matches!(args["action"].as_str(), Some("output" | "wait")) {
        // Best effort: a missing marker only keeps the record longer.
        let _ = fs::write(directory.join(COLLECTED), b"");
    }
    if let Some(mut launch) = output.execution.shell_launch.clone() {
        // The private owner uses a fixed internal table name. Only the validated external
        // directory identity is callable by this controller, including after owner exit.
        launch.job = Some(
            directory
                .file_name()
                .context("job name")?
                .to_string_lossy()
                .into_owned(),
        );
        output = output.with_shell_launch(launch);
    }
    Ok(output)
}

fn request_inner(directory: &Path, ws: &Workspace, args: &Value) -> Result<ToolOutput> {
    private_dir(directory)?;
    let record: Record = read_json(&directory.join("owner.json"))?;
    ensure!(record.root == ws.root, "job belongs to another workspace");
    if !record.owner.alive() {
        let finished = if directory.join("finished.json").exists() {
            Some(ToolOutput::from(read_json::<Reply>(
                &directory.join("finished.json"),
            )?))
        } else {
            None
        };
        if args["action"] == "kill" {
            ensure!(
                confirmed_dead(record.owner),
                "owner exit not confirmed; retry explicit forget after it exits"
            );
            forget(directory)?;
            return Ok(if finished.is_some() {
                ToolOutput::ok("forgot finished durable job".into())
            } else {
                ToolOutput::err("forgot interrupted durable job; final observation unavailable; command was NOT restarted; effects may be partial")
                    .with_effects(crate::runtime::execution::Effects::Unknown)
            });
        }
        if let Some(output) = finished {
            return Ok(output);
        }
        bail!(
            "owner interrupted or identity unverifiable; command was NOT restarted; effects may be partial"
        );
    }
    let exchange = (|| -> Result<ToolOutput> {
        let mut stream = connect(directory)?;
        stream.set_read_timeout(Some(Duration::from_secs(3)))?;
        stream.set_write_timeout(Some(Duration::from_secs(3)))?;
        // Recheck after connecting, before sending control authority to the endpoint.
        ensure!(
            record.owner.alive(),
            "owner identity changed while connecting"
        );
        serde_json::to_writer(&mut stream, args)?;
        stream.shutdown(std::net::Shutdown::Write)?;
        Ok(serde_json::from_reader::<_, Reply>(stream.take(MAX_WIRE))?.into())
    })();
    // The job can finish between identity validation and socket reply. Observe the atomic final
    // record in that race; never reconnect by spawning or replaying the command.
    exchange.or_else(|error| {
        if directory.join("finished.json").exists() {
            Ok(read_json::<Reply>(&directory.join("finished.json"))?.into())
        } else {
            Err(error)
        }
    })
}

pub(super) fn dispatch(
    ws: &Workspace,
    args: &Value,
    cancel: &AtomicBool,
    interrupt: &AtomicBool,
) -> Result<ToolOutput> {
    ensure!(
        !cancel.load(Ordering::Acquire) && !interrupt.load(Ordering::Acquire),
        "cancelled before durable action"
    );
    let action = req_str(args, "action").map_err(anyhow::Error::msg)?;
    ensure!(
        matches!(action, "start" | "list" | "output" | "wait" | "kill"),
        "durable jobs support only start/list/output/wait/kill; pipe-only, stdin closed"
    );
    let registry = registry(ws)?;
    if action == "start" {
        return start(ws, args, &registry, cancel);
    }
    if action == "list"
        || (action == "kill" && opt_bool(args, "all").map_err(anyhow::Error::msg)?)
    {
        let mut lines = Vec::new();
        let mut failed = false;
        for directory in job_dirs(&registry)? {
            let job = directory.file_name().context("job name")?.to_string_lossy();
            let request_args =
                json!({"action": if action == "kill" { "kill" } else { "list" }, "name": "job"});
            match request(&directory, ws, &request_args) {
                Ok(output) => {
                    failed |= output.is_error;
                    lines.push(format!("{job}: {}", output.text));
                }
                Err(error) => {
                    failed = true;
                    lines.push(format!("{job}: {error:#}"));
                }
            }
        }
        let text = if lines.is_empty() {
            "no durable background jobs".into()
        } else {
            lines.join("\n")
        };
        return Ok(if failed {
            ToolOutput::err(text)
        } else {
            ToolOutput::ok(text)
        });
    }
    let directory = registry.join(name(args)?);
    let mut forwarded = args.clone();
    forwarded["name"] = json!("job");
    if action != "wait" {
        return request(&directory, ws, &forwarded);
    }
    ensure!(
        args.get("ready").is_none_or(Value::is_null),
        "durable wait does not support ready; use until for log matching"
    );
    let seconds = opt_u64(args, "timeout")
        .map_err(anyhow::Error::msg)?
        .unwrap_or(5);
    ensure!(seconds <= 300, "wait timeout must be at most 300 seconds");
    let pattern = opt_str(args, "until")
        .map_err(anyhow::Error::msg)?
        .map(super::super::compile)
        .transpose()
        .map_err(anyhow::Error::msg)?;
    let end = Instant::now() + Duration::from_secs(if seconds == 0 { 300 } else { seconds });
    forwarded["action"] = json!("output");
    loop {
        ensure!(
            !cancel.load(Ordering::Acquire) && !interrupt.load(Ordering::Acquire),
            "wait cancelled; durable job remains owned"
        );
        let mut output = request(&directory, ws, &forwarded)?;
        let record: Record = read_json(&directory.join("owner.json"))?;
        if output.is_error
            || !record.owner.alive()
            || pattern
                .as_ref()
                .is_some_and(|regex| regex.is_match(&output.text))
        {
            return Ok(output);
        }
        if Instant::now() >= end {
            output.text = format!("wait timed out; job remains owned\n{}", output.text);
            return Ok(output);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn start(ws: &Workspace, args: &Value, registry: &Path, cancel: &AtomicBool) -> Result<ToolOutput> {
    start_with_owner(ws, args, registry, cancel, &std::env::current_exe()?)
}

/// Name the supported route rather than only the refused field: a model that asked for `ready`
/// still needs to confirm the service, and otherwise retries blind.
fn durable_start_refusal(field: &str) -> String {
    match field {
        "ready" | "until" => format!(
            "durable start does not accept {field}; nothing was started. Retry without {field}, then confirm readiness with `jobs` action=wait persist=true name=<same name> until=<log regex> timeout=<seconds>, or probe the port with a short shell.run check"
        ),
        _ => format!(
            "durable start does not accept {field}; nothing was started. Use a pipe command with closed stdin"
        ),
    }
}

fn start_with_owner(
    ws: &Workspace,
    args: &Value,
    registry: &Path,
    cancel: &AtomicBool,
    executable: &Path,
) -> Result<ToolOutput> {
    ensure!(!cancel.load(Ordering::Acquire), "cancelled before launch");
    let name = name(args)?;
    for field in [
        "pty",
        "stdin",
        "ready",
        "until",
        "until_exit",
        "call",
        "all",
        "rows",
        "cols",
    ] {
        ensure!(!present(args, field), "{}", durable_start_refusal(field));
    }
    let lifetime = opt_u64(args, "lifetime")
        .map_err(anyhow::Error::msg)?
        .unwrap_or(3600);
    ensure!(
        (1..=MAX_LIFETIME).contains(&lifetime),
        "lifetime must be 1..86400 seconds"
    );
    let command = req_str(args, "command").map_err(anyhow::Error::msg)?;
    ensure!(
        !command.trim().is_empty() && command.len() <= MAX_COMMAND,
        "command must be nonempty and at most 65536 bytes"
    );
    let cwd = match opt_str(args, "cwd").map_err(anyhow::Error::msg)? {
        Some(path) => ws.resolve(path).map_err(anyhow::Error::msg)?,
        None => ws.root.clone(),
    };
    ensure!(cwd.is_dir(), "cwd is not a directory");
    if let Some(refusal) = crate::tools::exec::cargo_target::preflight(ws, command) {
        return Ok(refusal);
    }
    if let Some(refusal) = crate::tools::exec::git_guard::guard(ws, command, &cwd) {
        return Ok(refusal);
    }
    // Serialize admission across independent controllers. Never prune or relaunch a live job.
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true);
    #[cfg(unix)]
    options.mode(0o600);
    let lock = private_fs::open_nofollow(&options, &registry.join(".lock"))?;
    lock.try_lock()
        .map_err(std::io::Error::from)
        .context("another controller is admitting a durable job")?;
    let lock = AdmissionLock(lock);
    let mut dirs = job_dirs(registry)?;
    if dirs.len() >= MAX_JOBS {
        reclaim_collected(&mut dirs)?;
    }
    ensure!(
        dirs.len() < MAX_JOBS,
        "at most 8 retained durable jobs: {}. Use `jobs` action=kill persist=true and the name of a finished job to forget its record",
        retained_summary(&dirs)
    );
    let directory = registry.join(name);
    #[cfg(unix)]
    ensure!(
        directory.join(CONTROL).as_os_str().as_encoded_bytes().len() < 104,
        "private socket path exceeds Unix limit; use a shorter job name or private DIAL_HOME path"
    );
    make_dir(&directory).context("job name already retained or cannot be created")?;
    drop(lock);
    let policy = ws.sandbox_policy();
    let serial_ports = policy.serial_ports();
    let (strict, mut deny, writes, network) = match policy {
        Policy::Strict {
            deny_read,
            extra_write,
            allow_network,
            ..
        } => (true, deny_read, extra_write, allow_network),
        Policy::Dev {
            deny_read,
            extra_write,
            allow_network,
            ..
        } => (false, deny_read, extra_write, allow_network),
    };
    deny.push(registry.parent().context("registry parent")?.to_owned());
    let mut forwarded = args.clone();
    forwarded["name"] = json!("job");
    forwarded["cwd"] = json!(cwd);
    let launch = Launch {
        directory: directory.clone(),
        root: ws.root.clone(),
        roots: ws.additional_roots.clone(),
        strict,
        deny,
        writes,
        network,
        serial_ports,
        network_rules: ws.network_rules().cloned(),
        unsandboxed: ws.unsandboxed,
        backend: ws.shell_backend,
        cargo_session: ws.cargo_session.clone(),
        artifacts: ws.artifacts().map(|store| store.root().to_owned()),
        args: forwarded,
        lifetime,
    };
    let mut spawn = Command::new(executable);
    #[cfg(not(test))]
    spawn.arg(super::OWNER_ARG);
    #[cfg(test)]
    spawn
        .args([
            "--exact",
            "tools::exec::background::durable::owner::tests::owner_fixture",
            "--nocapture",
        ])
        .env("DIAL_BG_TEST_OWNER", "1");
    spawn
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // SAFETY: setsid is async-signal-safe and touches no Rust state in the pre-exec child.
    #[cfg(unix)]
    unsafe {
        spawn.pre_exec(|| {
            if libc::setsid() < 0 {
                Err(std::io::Error::last_os_error())
            } else {
                Ok(())
            }
        });
    }
    #[cfg(unix)]
    let spawned = spawn.spawn();
    // A new process group with its own hidden console, so closing the controller's console does
    // not end it; it also leaves a containing job when that job allows breakaway.
    #[cfg(windows)]
    let spawned = {
        use std::os::windows::process::CommandExt;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        spawn.creation_flags(
            CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW | CREATE_BREAKAWAY_FROM_JOB,
        );
        spawn.spawn().or_else(|_| {
            spawn.creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
            spawn.spawn()
        })
    };
    let mut child = match spawned {
        Ok(child) => child,
        Err(error) => {
            let _ = fs::remove_dir(&directory);
            return Err(error.into());
        }
    };
    // Publish identity before delivering the one-use contract. Even an interrupted controller
    // leaves a verifiable owner, rather than an anonymous directory occupying a quota slot.
    let identity = (|| -> Result<()> {
        let owner =
            ProcId::of(child.id() as i32).context("cannot establish owner kernel identity")?;
        publish(
            &directory.join("owner.json"),
            &Record {
                owner,
                root: ws.root.clone(),
                lifetime_secs: Some(lifetime),
            },
        )
    })();
    if let Err(error) = identity {
        // No launch contract was sent, so this child cannot have started the command.
        drop(child.stdin.take());
        let _ = child.kill();
        if child.wait().is_ok() {
            forget(&directory)?;
        }
        return Err(error);
    }
    let launch_result = (|| -> Result<ToolOutput> {
        let end = Instant::now() + Duration::from_secs(10);
        let stdin = child.stdin.take().context("owner launch pipe missing")?;
        let payload = serde_json::to_vec(&launch)?;
        ensure!(
            payload.len() as u64 <= MAX_WIRE,
            "owner launch contract exceeds transfer limit"
        );
        #[cfg(unix)]
        {
            let mut stdin = stdin;
            crate::platform::io::set_nonblocking(&stdin)?;
            let mut remaining = payload.as_slice();
            while !remaining.is_empty() {
                ensure!(
                    Instant::now() < end && !cancel.load(Ordering::Acquire),
                    "launch acknowledgement interrupted; command is not retried; inspect durable list"
                );
                match stdin.write(remaining) {
                    Ok(0) => bail!("owner launch pipe closed; command is not retried"),
                    Ok(written) => remaining = &remaining[written..],
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        crate::platform::io::wait_writable(&stdin, Duration::from_millis(25))?;
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(error) => return Err(error.into()),
                }
            }
        }
        // Windows anonymous pipes expose no writable readiness: write from a helper thread, which
        // closes the pipe when done, and stop waiting at the same deadline.
        #[cfg(windows)]
        {
            use std::sync::mpsc::RecvTimeoutError;
            let (sent, written) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let mut stdin = stdin;
                let _ = sent.send(stdin.write_all(&payload));
            });
            loop {
                match written.recv_timeout(Duration::from_millis(25)) {
                    Ok(result) => {
                        result.context("owner launch pipe closed; command is not retried")?;
                        break;
                    }
                    Err(RecvTimeoutError::Timeout) => ensure!(
                        Instant::now() < end && !cancel.load(Ordering::Acquire),
                        "launch acknowledgement interrupted; command is not retried; inspect durable list"
                    ),
                    Err(RecvTimeoutError::Disconnected) => {
                        bail!("owner launch pipe closed; command is not retried")
                    }
                }
            }
        }
        loop {
            if directory.join("ready.json").exists() || directory.join("finished.json").exists() {
                return request(&directory, ws, &json!({"action":"list"}));
            }
            if let Some(status) = child.try_wait()? {
                record_launch_failure(
                    &directory,
                    &format!("owner exited before acknowledgement ({status})"),
                )?;
                return request(&directory, ws, &json!({"action":"list"}));
            }
            ensure!(
                Instant::now() < end && !cancel.load(Ordering::Acquire),
                "launch acknowledgement interrupted; command is not retried; inspect durable list"
            );
            std::thread::sleep(Duration::from_millis(25));
        }
    })();
    // Reap the direct helper without owning its lifetime; a controller exit does not kill it.
    std::thread::spawn(move || {
        if let Ok(status) = child.wait()
            && !directory.join("ready.json").exists()
            && !directory.join("finished.json").exists()
        {
            let _ = record_launch_failure(
                &directory,
                &format!("owner exited before acknowledgement ({status})"),
            );
        }
    });
    launch_result.map(|mut output| {
        output.text = format!(
            "durable {name} (lifetime {lifetime}s; survives controller exit): {}",
            output.text
        );
        output
    })
}

fn record_launch_failure(directory: &Path, reason: &str) -> Result<()> {
    let output = ToolOutput::err(format!(
        "durable launch failed: {reason}; command was NOT restarted; effects may be partial"
    ))
    .with_effects(crate::runtime::execution::Effects::Unknown);
    publish(&directory.join("finished.json"), &Reply::from(output))
}

pub(super) fn owner_main() -> Result<()> {
    let launch: Launch = serde_json::from_reader(std::io::stdin().lock().take(MAX_WIRE))?;
    private_dir(&launch.directory)?;
    let owner = ProcId::current().context("cannot establish owner kernel identity")?;
    publish(
        &launch.directory.join("owner.json"),
        &Record {
            owner,
            root: launch.root.clone(),
            lifetime_secs: Some(launch.lifetime),
        },
    )?;
    let directory = launch.directory.clone();
    match run_owner(launch) {
        Ok(()) => Ok(()),
        Err(error) => {
            record_launch_failure(&directory, &format!("{error:#}"))?;
            Err(error)
        }
    }
}

fn run_owner(launch: Launch) -> Result<()> {
    ensure!(
        (1..=MAX_LIFETIME).contains(&launch.lifetime),
        "invalid lifetime"
    );
    let control = Control::bind(&launch.directory)?;
    let mut ws = Workspace::new(&launch.root)?
        .with_policy(if launch.strict {
            Policy::Strict {
                deny_read: launch.deny,
                extra_write: launch.writes,
                allow_network: launch.network,
                serial_ports: launch.serial_ports,
            }
        } else {
            Policy::Dev {
                deny_read: launch.deny,
                extra_write: launch.writes,
                allow_network: launch.network,
                serial_ports: launch.serial_ports,
            }
        })
        .with_shell_backend(launch.backend)
        .with_network_rules(launch.network_rules);
    ws.additional_roots = launch.roots;
    if let Some(session) = launch.cargo_session {
        ws = ws.with_cargo_session(&session)?;
    }
    if let Some(root) = launch.artifacts {
        ws = ws.with_artifacts(crate::storage::artifact::ArtifactStore::new(&root)?);
    }
    if launch.unsandboxed {
        ws = ws.without_sandbox();
    }
    let bg = Background {
        table: Mutex::new(Table::default()),
        interrupt: AtomicBool::new(false),
        pty_allowed: false,
        unattended: AtomicBool::new(false),
    };
    let cancel = AtomicBool::new(false);
    let started = bg
        .start(&ws, &launch.args, None, &cancel)
        .map_err(anyhow::Error::msg)?;
    ensure!(!started.is_error, "command was refused: {}", started.text);
    // The owner's private table holds exactly one launch. The initial client request is
    // a list, not a read: link it to later snapshots without consuming output.
    let instance = bg
        .table()
        .procs
        .first()
        .context("missing durable job")?
        .instance;
    let launch_context = started
        .execution
        .shell_launch
        .context("native shell launch receipt missing")?;
    let ready = Ready {
        owner: ProcId::current().context("cannot verify the ready owner identity")?,
        token: crate::hex(&rand::random::<[u8; 32]>()),
    };
    publish(&launch.directory.join("ready.json"), &ready)?;
    let end = Instant::now() + Duration::from_secs(launch.lifetime);
    let mut killed_output = None;
    loop {
        let running = {
            let mut table = bg.table();
            table.refresh();
            table.running() != 0
        };
        if !running || Instant::now() >= end {
            let output = if let Some(output) = killed_output.take() {
                output
            } else if running {
                stop(&bg, &ws, "durable lifetime expired")?.0
            } else {
                // The process has exited, but its reader may still be saving the artifact.
                // For an exited entry, kill_entry only finishes the reader; it sends no signal.
                super::super::table::kill_entry(&bg.table, "job").map_err(anyhow::Error::msg)?;
                snapshot(&bg, &ws)?
            };
            publish(
                &launch.directory.join("finished.json"),
                &Reply::from(output),
            )?;
            break;
        }
        match control.accept()? {
            Some(mut stream) => {
                let result = (|| -> Result<Reply> {
                    let args: Value = serde_json::from_reader((&mut stream).take(4096))?;
                    let action = args["action"].as_str();
                    let mut stop_requested = None;
                    let admin = matches!(action, Some("admin_log" | "admin_stop"));
                    if admin {
                        ensure!(
                            args["token"].as_str() == Some(&ready.token),
                            "owner identity does not match"
                        );
                    }
                    let output = match action {
                        Some("list") => super::super::super::execution::with_instance(
                            bg.list().with_shell_launch(launch_context.clone()),
                            instance,
                        ),
                        Some("output" | "admin_log") => snapshot(&bg, &ws)?,
                        Some("kill" | "admin_stop") => {
                            let (output, stopped) = stop(&bg, &ws, "durable job killed")?;
                            if stopped {
                                killed_output = Some(output.clone());
                            }
                            if admin {
                                stop_requested = Some(stopped);
                            }
                            output
                        }
                        _ => bail!("control action is not allowed"),
                    };
                    Ok(Reply {
                        stop_requested,
                        admin_reply: admin,
                        ..Reply::from(output)
                    })
                })();
                let reply = result
                    .unwrap_or_else(|error| Reply::from(ToolOutput::err(format!("{error:#}"))));
                let _ = serde_json::to_writer(&mut stream, &reply);
            }
            None => std::thread::sleep(Duration::from_millis(25)),
        }
    }
    let _ = fs::remove_file(launch.directory.join(CONTROL));
    Ok(())
}

fn stop(bg: &Background, ws: &Workspace, reason: &str) -> Result<(ToolOutput, bool)> {
    let mut output = snapshot(bg, ws)?;
    // This table owns the unreaped child/group. There is no PID-based fallback from a record.
    let state = super::super::table::kill_entry(&bg.table, "job").map_err(anyhow::Error::msg)?;
    if !matches!(state, super::super::table::State::Running) {
        return Ok((output, false));
    }
    output.execution.process = None;
    if let Some(data) = output.data.as_mut().and_then(Value::as_object_mut) {
        data.remove("process");
    }
    output.text = format!("{reason}; effects may be partial\n{}", output.text);
    Ok((
        output.with_effects(crate::runtime::execution::Effects::Unknown),
        true,
    ))
}

fn snapshot(bg: &Background, ws: &Workspace) -> Result<ToolOutput> {
    // Durable reads are bounded repeatable snapshots, not a shared session cursor.
    {
        let table = bg.table();
        if let Some(proc) = table.procs.first() {
            lock(&proc.ring).cursor = 0;
        }
    }
    bg.output(ws, &json!({"name":"job"}))
        .map_err(anyhow::Error::msg)
}

// The fixtures exercise Unix ownership, modes, symlinks and signals.
#[cfg(all(test, unix))]
mod tests;
