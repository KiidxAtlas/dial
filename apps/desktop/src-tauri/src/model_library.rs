//! Public Hub browsing over HTTPS and explicit weight downloads through the official `hf` CLI.
//! The CLI owns download caching, authentication, integrity checks and retries.
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::State;
mod atomic;
mod progress;
mod runtime;
mod setup;
mod snapshots;
#[tauri::command]
pub async fn atomic_engine_setup(app: tauri::AppHandle) -> Result<bool, String> {
    let (program, cwd) = crate::app::runtime_cli(&app)?;
    runtime_setup_with(app, program, cwd, "atomic".into(), None).await
}
pub(crate) async fn runtime_setup_with(
    app: tauri::AppHandle,
    program: std::path::PathBuf,
    cwd: Option<std::path::PathBuf>,
    runtime: String,
    progress: crate::updates::Progress,
) -> Result<bool, String> {
    let running = crate::setups::begin(&runtime)?;
    let cancel = running.cancel.clone();
    match runtime::setup(app, program, cwd, runtime, progress, cancel).await {
        Err(error) if error == crate::setups::CANCELLED => Ok(false),
        result => result,
    }
}
#[tauri::command]
pub async fn model_hub_setup(
    app: tauri::AppHandle,
    webview: tauri::Webview,
    progress: Option<tauri::ipc::JavaScriptChannelId>,
) -> Result<bool, String> {
    setup::setup(app, progress.map(|id| id.channel_on(webview))).await
}

const HF_MODELS_API: &str = "https://huggingface.co/api/models";
const HF_QUERY_TIMEOUT: Duration = Duration::from_secs(30);
const HF_MAX_OUTPUT: u64 = 4 << 20;
#[derive(Deserialize)]
struct Model {
    repo: String,
    revision: String,
    file: Option<String>,
    #[serde(default)]
    companions: Vec<String>,
}

/// A Hub repo id, `owner/name`: letters, digits, `-`, `_` and `.`, never an option or a path.
fn valid_repo(repo: &str) -> bool {
    let part = |p: &str| {
        !p.is_empty()
            && !p.starts_with(['-', '.'])
            && !p.contains("--")
            && !p.contains("..")
            && p.chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
    };
    repo.split_once('/')
        .is_some_and(|(owner, name)| part(owner) && part(name))
}

/// A file inside a repo, as the Hub lists it: relative, no `..`, never an option.
fn valid_file(file: &str) -> bool {
    !file.is_empty()
        && !file.starts_with(['-', '/'])
        && !file.contains('\\')
        && file
            .split('/')
            .all(|p| !p.is_empty() && p != "." && p != "..")
}

/// GGUF split weights need every shard; this UI only downloads a single GGUF file.
fn split_gguf(path: &str) -> bool {
    let path = path.to_ascii_lowercase();
    let Some((prefix, total)) = path
        .strip_suffix(".gguf")
        .and_then(|s| s.rsplit_once("-of-"))
    else {
        return false;
    };
    let Some((_, part)) = prefix.rsplit_once('-') else {
        return false;
    };
    let number = |s: &str| {
        (s.len() == 5 && s.bytes().all(|b| b.is_ascii_digit()))
            .then(|| s.parse::<u32>().ok())
            .flatten()
    };
    matches!((number(part), number(total)), (Some(i), Some(n)) if n > 1 && i > 0 && i <= n)
}

fn hf(program: &Path, cache: &Path) -> Command {
    let mut cmd = Command::new(program);
    crate::launcher::without_console(&mut cmd);
    cmd.current_dir(std::env::temp_dir()).stdin(Stdio::null());
    cmd.env("HF_HUB_CACHE", cache);
    cmd
}

fn hf_missing(e: std::io::Error) -> String {
    if e.kind() == std::io::ErrorKind::NotFound {
        "The Hugging Face helper was not found. Choose Set up model downloads in the Model Library."
            .into()
    } else {
        format!("Could not run the Hugging Face CLI: {e}")
    }
}

/// `hf download` for `repo`: a curated model at its pinned revision and file, or any other Hub
/// repo (its whole main branch, or just `file`).
fn download_command(
    program: &Path,
    cache: &Path,
    repo: &str,
    file: Option<&str>,
) -> Result<(Command, bool), String> {
    if file.is_some_and(split_gguf) {
        return Err("Split GGUF models are not supported by the Model Library".into());
    }
    let models: Vec<Model> = serde_json::from_str(include_str!("../../src/modelLibrary.json"))
        .map_err(|_| "Model catalog unavailable")?;
    let mut cmd = hf(program, cache);
    let mut files = Vec::new();
    if let Some(m) = models
        .into_iter()
        .find(|m| m.repo == repo && (file.is_none() || file == m.file.as_deref()))
    {
        cmd.args(["download", &m.repo, "--revision", &m.revision]);
        if let Some(selected) = m.file {
            files.push(selected);
            if file.is_none() {
                files.extend(m.companions);
            }
        }
    } else {
        if !valid_repo(repo) {
            return Err("Not a Hugging Face model id".into());
        }
        cmd.args(["download", repo]);
        if let Some(file) = file {
            if !valid_file(file) {
                return Err("Not a file in that model".into());
            }
            files.push(file.to_owned());
        }
    }
    cmd.args(&files);
    progress::configure(&mut cmd);
    cmd.stdout(Stdio::null()).stderr(Stdio::piped());
    // hf downloads exactly one filename directly; zero or multiple filenames use snapshot_download.
    Ok((cmd, files.len() == 1))
}

/// Run `cmd` with a deadline and bounded stdout/stderr; kills the child on timeout.
fn run_bounded(
    mut cmd: Command,
    timeout: Duration,
) -> Result<(std::process::ExitStatus, Vec<u8>, Vec<u8>), String> {
    let output = crate::launcher::run_captured(&mut cmd, timeout, HF_MAX_OUTPUT, hf_missing)?;
    Ok((output.status, output.stdout, output.stderr))
}

fn hub_client() -> Result<reqwest::blocking::Client, String> {
    dial_core::install_tls_provider();
    reqwest::blocking::Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| format!("Could not initialize Hugging Face connection: {e}"))
}

fn hub_page<T: DeserializeOwned>(
    request: reqwest::blocking::RequestBuilder,
) -> Result<(T, Option<String>), String> {
    let response = request
        .send()
        .map_err(|e| format!("Could not reach Hugging Face: {e}"))?;
    if !response.status().is_success() {
        return Err(format!(
            "Hugging Face returned HTTP {}",
            response.status().as_u16()
        ));
    }
    let next = response
        .headers()
        .get(reqwest::header::LINK)
        .and_then(|link| link.to_str().ok())
        .and_then(next_link)
        .map(str::to_owned);
    let mut bytes = Vec::new();
    response
        .take(HF_MAX_OUTPUT + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("Could not read Hugging Face response: {e}"))?;
    if bytes.len() as u64 > HF_MAX_OUTPUT {
        return Err("Hugging Face response exceeds the size limit".into());
    }
    let page = serde_json::from_slice(&bytes)
        .map_err(|e| format!("Unexpected Hugging Face response: {e}"))?;
    Ok((page, next))
}

fn next_link(header: &str) -> Option<&str> {
    header.split(',').find_map(|link| {
        let (url, attributes) = link.trim().strip_prefix('<')?.split_once('>')?;
        attributes
            .split(';')
            .any(|attr| attr.trim() == "rel=\"next\"")
            .then_some(url)
    })
}

fn search_params<'a>(
    query: &'a str,
    format: &str,
    sort: &str,
) -> Result<Vec<(&'static str, &'a str)>, String> {
    let filter = match format {
        "MLX" => "mlx",
        "GGUF" => "gguf",
        "Images" => "text-to-image",
        _ => return Err("Choose MLX, GGUF or Images".into()),
    };
    let sort = match sort {
        "" | "downloads" => "downloads",
        "trending" => "trendingScore",
        "likes" => "likes",
        "recent" => "lastModified",
        _ => return Err("Sort by downloads, trending, likes or recent".into()),
    };
    let mut params = vec![
        ("filter", filter),
        ("sort", sort),
        ("direction", "-1"),
        ("limit", "40"),
    ];
    params.extend(
        [
            "downloads",
            "likes",
            "pipeline_tag",
            "lastModified",
            "safetensors",
            "gguf",
        ]
        .map(|field| ("expand", field)),
    );
    if !query.trim().is_empty() {
        params.push(("search", query.trim()));
    }
    Ok(params)
}

fn search_url(query: &str, format: &str, sort: &str) -> Result<reqwest::Url, String> {
    let params = search_params(query, format, sort)?;
    reqwest::Url::parse_with_params(HF_MODELS_API, params).map_err(|e| e.to_string())
}

fn search_hub(query: &str, format: &str, sort: &str) -> Result<Vec<HubModel>, String> {
    let url = search_url(query, format, sort)?;
    let (found, _): (Vec<HubListing>, _) =
        hub_page(hub_client()?.get(url).timeout(HF_QUERY_TIMEOUT))?;
    Ok(found.into_iter().map(HubModel::from).collect())
}

/// `safetensors` or `gguf` metadata from the Hub; only the fields shown are read.
#[derive(Deserialize, Default)]
struct WeightInfo {
    total: Option<u64>,
    context_length: Option<u64>,
}

/// One model from the Hub search API.
#[derive(Deserialize)]
struct HubListing {
    id: String,
    #[serde(default)]
    downloads: u64,
    #[serde(default)]
    likes: u64,
    #[serde(default)]
    pipeline_tag: Option<String>,
    #[serde(rename = "lastModified", default)]
    last_modified: Option<String>,
    #[serde(default)]
    safetensors: Option<WeightInfo>,
    #[serde(default)]
    gguf: Option<WeightInfo>,
}

/// A model found on the Hub.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HubModel {
    id: String,
    #[serde(default)]
    downloads: u64,
    #[serde(default)]
    likes: u64,
    #[serde(default, rename = "pipeline_tag")]
    pipeline_tag: Option<String>,
    /// Parameter count reported by the Hub, from GGUF or safetensors metadata. The Hub counts a
    /// quantized MLX repo's packed weights as the parameters they encode, so its total is used as is.
    #[serde(default)]
    params: Option<u64>,
    #[serde(default)]
    context_length: Option<u64>,
    #[serde(default)]
    last_modified: Option<String>,
}

impl From<HubListing> for HubModel {
    fn from(m: HubListing) -> Self {
        let gguf = m.gguf.unwrap_or_default();
        let tensors = m.safetensors.unwrap_or_default();
        Self {
            id: m.id,
            downloads: m.downloads,
            likes: m.likes,
            pipeline_tag: m.pipeline_tag,
            params: gguf
                .total
                .filter(|&n| n > 0)
                .or(tensors.total)
                .filter(|&n| n > 0),
            context_length: gguf.context_length.filter(|&n| n > 0),
            last_modified: m.last_modified,
        }
    }
}

/// Search the Hub for MLX, GGUF or image models.
#[tauri::command]
pub async fn model_hub_search(
    query: String,
    format: String,
    sort: Option<String>,
) -> Result<Vec<HubModel>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        search_hub(&query, &format, sort.as_deref().unwrap_or(""))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// A file in a Hub repo.
#[derive(Serialize, Deserialize)]
pub struct HubFile {
    path: String,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    split: bool,
}

#[derive(Deserialize)]
struct TreeEntry {
    #[serde(rename = "type")]
    kind: String,
    path: String,
    #[serde(default)]
    size: u64,
}

fn next_tree_page(endpoint: &reqwest::Url, next: &str) -> Result<reqwest::Url, String> {
    let url = endpoint
        .join(next)
        .map_err(|_| "Invalid Hugging Face pagination link")?;
    if url.origin() != endpoint.origin()
        || url.path() != endpoint.path()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err("Invalid Hugging Face pagination link".into());
    }
    Ok(url)
}

fn hub_files(repo: &str) -> Result<Vec<HubFile>, String> {
    if !valid_repo(repo) {
        return Err("Not a Hugging Face model id".into());
    }
    let endpoint = reqwest::Url::parse(&format!("{HF_MODELS_API}/{repo}/tree/main?recursive=true"))
        .map_err(|_| "Not a Hugging Face model id")?;
    let client = hub_client()?;
    let deadline = Instant::now() + HF_QUERY_TIMEOUT;
    let mut url = endpoint.clone();
    let mut files = Vec::new();
    // Bound the total time and number of pages, including a malformed repeating cursor.
    for _ in 0..32 {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err("Hugging Face file listing timed out".into());
        }
        let (entries, next): (Vec<TreeEntry>, _) = hub_page(client.get(url).timeout(remaining))?;
        files.extend(
            entries
                .into_iter()
                .filter(|entry| entry.kind == "file" && valid_file(&entry.path))
                .map(|entry| HubFile {
                    split: split_gguf(&entry.path),
                    path: entry.path,
                    size: entry.size,
                }),
        );
        let Some(next) = next else { return Ok(files) };
        url = next_tree_page(&endpoint, &next)?;
    }
    Err("Hugging Face file listing exceeds the page limit".into())
}

/// The files in `repo` on the Hub, with sizes, so a download can be sized before it starts.
#[tauri::command]
pub async fn model_hub_files(repo: String) -> Result<Vec<HubFile>, String> {
    tauri::async_runtime::spawn_blocking(move || hub_files(&repo))
        .await
        .map_err(|e| e.to_string())?
}

/// Physical memory on this computer, so the library can judge model fit before any engine runs.
#[tauri::command]
pub fn model_host_memory() -> Option<u64> {
    host_memory().filter(|&n| n > 0)
}

#[cfg(target_os = "macos")]
fn host_memory() -> Option<u64> {
    let mut bytes: u64 = 0;
    let mut len = std::mem::size_of::<u64>();
    // SAFETY: `hw.memsize` is a u64; `len` names the buffer's size and no new value is set.
    let ok = unsafe {
        libc::sysctlbyname(
            c"hw.memsize".as_ptr(),
            (&raw mut bytes).cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    } == 0;
    ok.then_some(bytes)
}

#[cfg(all(unix, not(target_os = "macos")))]
fn host_memory() -> Option<u64> {
    // SAFETY: sysconf only reads system configuration.
    let (pages, size) = unsafe {
        (
            libc::sysconf(libc::_SC_PHYS_PAGES),
            libc::sysconf(libc::_SC_PAGESIZE),
        )
    };
    (pages > 0 && size > 0).then(|| pages as u64 * size as u64)
}

#[cfg(windows)]
fn host_memory() -> Option<u64> {
    use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut status = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: `status` is a correctly sized MEMORYSTATUSEX with dwLength set.
    unsafe { GlobalMemoryStatusEx(&mut status) }
        .ok()
        .map(|_| status.ullTotalPhys)
}

#[cfg(not(any(unix, windows)))]
fn host_memory() -> Option<u64> {
    None
}

#[cfg(test)]
#[test]
fn host_memory_reports_physical_ram() {
    let bytes = model_host_memory().expect("physical memory");
    assert!(bytes >= 512 << 20, "{bytes}");
}

#[derive(Default)]
pub struct Downloads(std::sync::Arc<Mutex<Job>>);
#[derive(Default)]
struct Job {
    child: Option<Child>,
    cache_lock: Option<CacheRepoLock>,
    status: Status,
    started: Option<Instant>,
    report: std::sync::Arc<Mutex<progress::Report>>,
    progress_line: Vec<u8>,
}
#[derive(Default, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    repo: String,
    running: bool,
    message: String,
    file: Option<String>,
    expected_bytes: u64,
    #[serde(flatten)]
    progress: progress::Metrics,
    elapsed_secs: u64,
    retryable: bool,
    completed: bool,
}
impl Job {
    fn refresh(&mut self) -> Result<(), String> {
        if let Some(t) = self.started {
            self.status.elapsed_secs = t.elapsed().as_secs();
        }
        let Some(child) = self.child.as_mut() else {
            return Ok(());
        };
        let exit = child.try_wait().map_err(|e| e.to_string())?;
        // Snapshot after try_wait so the final counters/error are seen. Never wait for EOF:
        // a helper subprocess can inherit stderr and outlive the download or its cancellation.
        if let Some(stderr) = child.stderr.as_mut()
            && progress::drain_snapshot(stderr, &mut self.progress_line, &self.report).is_err()
        {
            child.stderr.take();
        }
        let report = self
            .report
            .lock()
            .map_err(|_| "Download progress unavailable")?
            .clone();
        self.status.progress = report.metrics;
        if let Some(exit) = exit {
            self.progress_line.clear();
            self.child = None;
            self.cache_lock = None;
            self.status.running = false;
            self.started = None;
            self.status.completed = exit.success();
            self.status.message = if exit.success() {
                "Download complete. Open the session model picker to use it.".into()
            } else {
                self.status.retryable = true;
                let advice = report.recovery.unwrap_or("Check your connection, free disk space and Hugging Face CLI installation, then retry.");
                format!("Download failed ({exit}). {advice}")
            };
        }
        Ok(())
    }
    fn cancel(&mut self) -> Result<(), String> {
        self.refresh()?;
        if let Some(child) = self.child.as_mut() {
            child
                .kill()
                .and_then(|_| child.wait())
                .map_err(|e| e.to_string())?;
            self.child = None;
            self.progress_line.clear();
            self.cache_lock = None;
            self.status.running = false;
            self.started = None;
            self.status.retryable = true;
            self.status.message = "Stopped. Cached files can be reused on retry.".into();
        }
        Ok(())
    }
}
impl Downloads {
    pub(crate) fn running(&self) -> bool {
        let mut job = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let _ = job.refresh();
        job.child.is_some()
    }

    pub fn stop(&self) {
        let _ = self.0.lock().unwrap_or_else(|e| e.into_inner()).cancel();
    }
}
#[tauri::command]
pub fn model_download_status(downloads: State<'_, Downloads>) -> Result<Status, String> {
    let mut job = downloads
        .0
        .lock()
        .map_err(|_| "Download manager unavailable")?;
    job.refresh()?;
    Ok(job.status.clone())
}
#[tauri::command]
pub async fn model_download_start(
    app: tauri::AppHandle,
    downloads: State<'_, Downloads>,
    repo: String,
    file: Option<String>,
    expected_bytes: u64,
) -> Result<Option<Status>, String> {
    let handle = app.clone();
    let Some(program) = tauri::async_runtime::spawn_blocking(move || setup::hf_program(&handle))
        .await
        .map_err(|e| e.to_string())??
    else {
        return Ok(None);
    };
    let _start = crate::app::starting_service(&app)?;
    let mut job = downloads
        .0
        .lock()
        .map_err(|_| "Download manager unavailable")?;
    job.refresh()?;
    if job.child.is_some() {
        return Err("A model is already downloading in this window".into());
    }
    let cache = hub_cache().ok_or("No Hugging Face cache folder")?;
    let lock = lock_cache_repo(&cache, &repo)?;
    let (mut command, single_file) = download_command(&program, &cache, &repo, file.as_deref())?;
    let child = match command.spawn() {
        Ok(child) => child,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(hf_missing(e)),
    };
    job.report = std::sync::Arc::new(Mutex::new(progress::Report::new(single_file)));
    job.started = Some(Instant::now());
    job.child = Some(child);
    job.cache_lock = Some(lock);
    job.status = Status {
        repo,
        running: true,
        message: "Downloading to your Hugging Face cache…".into(),
        file,
        expected_bytes,
        ..Status::default()
    };
    // Release the cache lock even if the user closes the Model Library while hf runs.
    let downloads = std::sync::Arc::downgrade(&downloads.0);
    let report = job.report.clone();
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(std::time::Duration::from_millis(100));
            let Some(downloads) = downloads.upgrade() else {
                break;
            };
            let Ok(mut job) = downloads.lock() else { break };
            if !std::sync::Arc::ptr_eq(&job.report, &report) {
                break;
            }
            if job.refresh().is_err() || !job.status.running {
                break;
            }
        }
    });
    Ok(Some(job.status.clone()))
}
#[tauri::command]
pub fn model_download_cancel(downloads: State<'_, Downloads>) -> Result<Status, String> {
    let mut job = downloads
        .0
        .lock()
        .map_err(|_| "Download manager unavailable")?;
    job.cancel()?;
    Ok(job.status.clone())
}

/// A model repo already in the local Hugging Face cache.
#[derive(Serialize, Debug, PartialEq)]
pub struct CachedModel {
    repo: String,
    bytes: u64,
    files: Vec<snapshots::CachedFile>,
}

/// Match the engine's config::paths::hf_cache. Never resolve overrides against a window's
/// working directory or the temporary directory used for the helper.
fn hub_cache_from(
    mut var: impl FnMut(&str) -> Option<std::ffi::OsString>,
) -> Option<std::path::PathBuf> {
    use std::path::PathBuf;
    let mut get = |name: &str| var(name).map(PathBuf::from).filter(|p| p.is_absolute());
    let (home, fallback) = if cfg!(windows) {
        ("USERPROFILE", "HOME")
    } else {
        ("HOME", "USERPROFILE")
    };
    get("HF_HUB_CACHE")
        .or_else(|| get("HUGGINGFACE_HUB_CACHE"))
        .or_else(|| get("HF_HOME").map(|p| p.join("hub")))
        .or_else(|| get("XDG_CACHE_HOME").map(|p| p.join("huggingface/hub")))
        .or_else(|| {
            get(home)
                .or_else(|| get(fallback))
                .map(|p| p.join(".cache/huggingface/hub"))
        })
}

fn hub_cache() -> Option<std::path::PathBuf> {
    hub_cache_from(|k| std::env::var_os(k))
}

/// Model repos in `cache` (`models--owner--name` folders), largest first. Sizes count the
/// downloaded blobs and unlinked snapshot files; partial downloads (`*.incomplete`) are left out.
fn cached_models_in(cache: &Path) -> Result<Vec<CachedModel>, String> {
    let entries = match std::fs::read_dir(cache) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("Cannot open the Hugging Face cache: {e}")),
    };
    let mut out: Vec<CachedModel> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let repo = name.strip_prefix("models--")?.replacen("--", "/", 1);
            if !valid_repo(&repo) || !snapshots::real_dir(&entry.path()) {
                return None;
            }
            let mut files = Vec::new();
            let snapshot_bytes = snapshots::walk(&entry.path(), |_, f| files.push(f));
            files.sort_by(|a, b| a.path.cmp(&b.path).then(a.revision.cmp(&b.revision)));
            let bytes = std::fs::read_dir(entry.path().join("blobs"))
                .map(|blobs| {
                    blobs
                        .flatten()
                        .filter(|b| !b.file_name().to_string_lossy().ends_with(".incomplete"))
                        // Follow links: a blob may be a symlink to weights kept elsewhere.
                        .filter_map(|b| std::fs::metadata(b.path()).ok())
                        .filter(|m| m.is_file())
                        .map(|m| m.len())
                        .sum::<u64>()
                })
                .unwrap_or(0)
                + snapshot_bytes;
            (bytes > 0 || !files.is_empty()).then_some(CachedModel { repo, bytes, files })
        })
        .collect();
    out.sort_by(|a, b| b.bytes.cmp(&a.bytes).then(a.repo.cmp(&b.repo)));
    Ok(out)
}

/// Models already downloaded to the Hugging Face cache, read from disk (no `hf` needed).
#[tauri::command]
pub async fn model_cache_list() -> Result<Vec<CachedModel>, String> {
    tauri::async_runtime::spawn_blocking(|| {
        let cache = hub_cache().ok_or("No absolute Hugging Face cache folder; set HF_HUB_CACHE")?;
        cached_models_in(&cache)
    })
    .await
    .map_err(|e| format!("Cache scan did not finish: {e}"))?
}

/// Delete `repo`'s folder from `cache` and return the bytes freed. Only a real `models--owner--name`
/// folder directly in the cache is removed; links inside it are unlinked, never followed.
fn remove_cached_in(cache: &std::path::Path, repo: &str) -> Result<u64, String> {
    if !valid_repo(repo) {
        return Err("Not a Hugging Face model id".into());
    }
    let dir = cache.join(format!("models--{}", repo.replacen('/', "--", 1)));
    if !snapshots::real_dir(&dir) {
        return Err(format!("{repo} is not a cached model folder"));
    }
    let bytes = cached_models_in(cache)?
        .into_iter()
        .find(|m| m.repo == repo)
        .map_or(0, |m| m.bytes);
    std::fs::remove_dir_all(&dir).map_err(|e| format!("Could not remove {repo}: {e}"))?;
    Ok(bytes)
}

struct CacheRepoLock(std::fs::File);

impl Drop for CacheRepoLock {
    fn drop(&mut self) {
        // On Unix a concurrent fork can keep the locked file description open until exec.
        // End this job's lock explicitly rather than waiting for the last copy to close.
        let _ = self.0.unlock();
    }
}

/// Serialize Desktop downloads and removals across project windows. The lock file
/// stays outside the repo directory, which a removal deletes in its entirety.
fn lock_cache_repo(cache: &std::path::Path, repo: &str) -> Result<CacheRepoLock, String> {
    if !valid_repo(repo) {
        return Err("Not a Hugging Face model id".into());
    }
    let locks = cache.join(".dial-desktop-locks");
    let file = (|| -> std::io::Result<_> {
        std::fs::create_dir_all(&locks)?;
        std::fs::File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(locks.join(repo.replacen('/', "--", 1)))
    })()
    .map_err(|e| format!("Could not open the model cache lock: {e}"))?;
    file.try_lock().map_err(|e| {
        format!("Could not lock {repo}; another window may be downloading or removing it: {e}")
    })?;
    Ok(CacheRepoLock(file))
}

/// Remove a downloaded model from the Hugging Face cache (not while it is downloading).
#[tauri::command]
pub async fn model_cache_remove(repo: String) -> Result<u64, String> {
    let cache = hub_cache().ok_or("No Hugging Face cache folder")?;
    tauri::async_runtime::spawn_blocking(move || {
        let _lock = lock_cache_repo(&cache, &repo)?;
        remove_cached_in(&cache, &repo)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Remove one GGUF entry, not the repository or any shared backing blob.
#[tauri::command]
pub async fn model_cache_remove_file(
    repo: String,
    revision: String,
    file: String,
) -> Result<(), String> {
    let cache = hub_cache().ok_or("No Hugging Face cache folder")?;
    tauri::async_runtime::spawn_blocking(move || {
        let _lock = lock_cache_repo(&cache, &repo)?;
        snapshots::remove(&cache, &repo, &revision, &file)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn download_command(repo: &str, file: Option<&str>) -> Result<Command, String> {
        super::download_command(Path::new("hf"), &std::env::temp_dir(), repo, file)
            .map(|(cmd, _)| cmd)
    }
    #[test]
    fn inkling_bundle_downloads_pinned_pair_but_file_picker_downloads_only_requested_file() {
        let repo = "AtomicChat/Inkling-2-Mini-GGUF";
        let target = "Inkling-2-Mini-AD-IQ2_M.gguf";
        let args = |file| {
            download_command(repo, file)
                .unwrap()
                .get_args()
                .map(|a| a.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            args(None),
            [
                "download",
                repo,
                "--revision",
                "309509848b3151419aa26d069eb03db57fd29a00",
                target,
                "dspark-Inkling-2-Mini-Q8_0.gguf"
            ]
        );
        assert_eq!(args(Some(target)).last().unwrap(), target);
        for (repo, file, single) in [
            (repo, None, false),
            (repo, Some(target), true),
            ("org/model", None, false),
            ("Qwen/Qwen2.5-Coder-1.5B-Instruct-GGUF", None, true),
        ] {
            assert_eq!(
                super::download_command(Path::new("hf"), &std::env::temp_dir(), repo, file)
                    .unwrap()
                    .1,
                single
            );
        }
    }
    #[test]
    fn split_gguf_shards_are_not_individual_downloads() {
        for shard in ["q/model-00001-of-00002.gguf", "q/model-00002-of-00002.GGUF"] {
            assert!(split_gguf(shard));
            assert!(download_command("test/model", Some(shard)).is_err());
        }
        assert!(!split_gguf("q/model-Q4_K_M.gguf"));
        assert!(!split_gguf("q/model-00001-of-00001.gguf"));
    }

    #[test]
    fn cache_locks_exclude_independent_handles_for_the_same_repo() {
        let dir = tempfile::tempdir().unwrap();
        let download = lock_cache_repo(dir.path(), "org/model").unwrap();
        // A fork duplicates the open file description. Keep an equivalent copy alive across
        // release without forking a multithreaded test process or relying on a scheduling race.
        #[cfg(unix)]
        let _inherited = download.0.try_clone().unwrap();
        assert!(lock_cache_repo(dir.path(), "org/model").is_err());
        lock_cache_repo(dir.path(), "org/another").unwrap();
        drop(download);
        lock_cache_repo(dir.path(), "org/model").unwrap();
    }

    #[test]
    fn only_catalog_assets_or_hub_ids_can_be_requested() {
        assert!(download_command("--local-dir", None).is_err());
        let cmd = download_command("Qwen/Qwen2.5-Coder-1.5B-Instruct-GGUF", None).unwrap();
        assert_eq!(
            cmd.get_args().last().unwrap(),
            "qwen2.5-coder-1.5b-instruct-q4_k_m.gguf"
        );
        let cmd =
            download_command("bartowski/Some-Model-GGUF", Some("q/Model-Q4_K_M.gguf")).unwrap();
        let args: Vec<_> = cmd.get_args().collect();
        assert_eq!(
            args,
            [
                "download",
                "bartowski/Some-Model-GGUF",
                "q/Model-Q4_K_M.gguf"
            ]
        );
        for (repo, file) in [
            ("owner", None),
            ("-x/y", None),
            ("a/../b", None),
            ("a/b/c", None),
            ("a/b", Some("--local-dir=/tmp")),
            ("a/b", Some("../x")),
            ("a/b", Some("/etc/passwd")),
        ] {
            assert!(download_command(repo, file).is_err(), "{repo} {file:?}");
        }
    }

    #[test]
    fn search_encodes_the_query_and_uses_hub_sort_names() {
        let url = search_url(" --token x &sort=likes ", "GGUF", "trending").unwrap();
        let pairs: Vec<_> = url.query_pairs().collect();
        let values = |key: &str| {
            pairs
                .iter()
                .filter(|(k, _)| k == key)
                .map(|(_, v)| v.as_ref())
                .collect::<Vec<_>>()
        };
        assert_eq!(values("search"), ["--token x &sort=likes"]);
        assert_eq!(values("filter"), ["gguf"]);
        assert_eq!(values("sort"), ["trendingScore"]);
        assert_eq!(values("expand").len(), 6);
        let browse = search_params(" ", "MLX", "recent").unwrap();
        assert!(browse.contains(&("sort", "lastModified")));
        assert!(!browse.iter().any(|(k, _)| *k == "search"));
        assert!(
            search_params("", "Images", "")
                .unwrap()
                .contains(&("filter", "text-to-image"))
        );
        assert!(search_params("q", "exe", "").is_err());
        assert!(search_params("q", "GGUF", "--token").is_err());
    }

    #[test]
    fn pagination_follows_only_the_same_repo_tree() {
        let endpoint =
            reqwest::Url::parse("https://huggingface.co/api/models/a/b/tree/main?recursive=true")
                .unwrap();
        let link =
            next_link(r#"<?cursor=old>; rel="prev", <?recursive=true&cursor=more>; rel="next""#)
                .unwrap();
        assert_eq!(
            next_tree_page(&endpoint, link).unwrap().query(),
            Some("recursive=true&cursor=more")
        );
        assert!(next_link(r#"<?cursor=old>; rel="prev""#).is_none());
        for link in [
            "//other.example/api/models/a/b/tree/main",
            "/api/models/a/c/tree/main",
            "http://huggingface.co/api/models/a/b/tree/main",
        ] {
            assert!(next_tree_page(&endpoint, link).is_err());
        }
    }

    #[test]
    fn search_results_carry_size_metadata_from_gguf_or_safetensors() {
        let raw = r#"[{"id":"a/gguf","downloads":3,"gguf":{"total":3075098624,"context_length":65536,"chat_template":"x"},"lastModified":"2025-07-08T23:42:28+00:00"},
            {"id":"b/mlx","safetensors":{"parameters":{"BF16":5},"total":27356728560}},{"id":"c/none"}]"#;
        let found: Vec<HubModel> = serde_json::from_str::<Vec<HubListing>>(raw)
            .unwrap()
            .into_iter()
            .map(HubModel::from)
            .collect();
        assert_eq!(
            (found[0].params, found[0].context_length),
            (Some(3075098624), Some(65536))
        );
        assert_eq!(
            found[0].last_modified.as_deref(),
            Some("2025-07-08T23:42:28+00:00")
        );
        assert_eq!(
            (found[1].params, found[1].context_length),
            (Some(27356728560), None)
        );
        assert_eq!((found[2].params, found[2].downloads), (None, 0));
        // A quantized MLX repo reports the parameters its packed weights encode; an empty GGUF
        // total does not hide the safetensors one.
        let raw = r#"[{"id":"d/mlx-4bit","safetensors":{"parameters":{"U32":3212574720,"F16":175104},"total":3212749824}},
            {"id":"e/both","gguf":{"total":0},"safetensors":{"total":7}},{"id":"f/empty","gguf":{"total":0}}]"#;
        let params: Vec<_> = serde_json::from_str::<Vec<HubListing>>(raw)
            .unwrap()
            .into_iter()
            .map(|m| HubModel::from(m).params)
            .collect();
        assert_eq!(params, [Some(3212749824), Some(7), None]);
        let json = serde_json::to_value(&found[0]).unwrap();
        assert_eq!(
            (
                json["pipeline_tag"].is_null(),
                json["contextLength"].as_u64()
            ),
            (true, Some(65536))
        );
    }

    /// Searches the live Hub: `cargo test -- --ignored live_hub_search --nocapture`.
    #[test]
    #[ignore]
    fn live_hub_search() {
        let found = search_hub("qwen coder", "GGUF", "").unwrap();
        assert!(found.len() > 4, "only {} results", found.len());
        let files = hub_files(&found[0].id).unwrap();
        let gguf: Vec<_> = files.iter().filter(|f| f.path.ends_with(".gguf")).collect();
        println!(
            "HUB {} results; {} has {} gguf files",
            found.len(),
            found[0].id,
            gguf.len()
        );
        assert!(gguf.iter().any(|f| f.size > 100_000_000));
    }

    #[cfg(unix)]
    #[test]
    fn finished_jobs_keep_the_exact_selection_and_only_unsuccessful_jobs_offer_retry() {
        for (script, cancel, retryable) in [
            ("exit 0", false, false),
            ("printf 'disk full' >&2; exit 1", false, true),
            ("exec sleep 30", true, true),
        ] {
            let mut cmd = Command::new("/bin/sh");
            cmd.args(["-c", script]).stderr(Stdio::piped());
            let mut child = cmd.spawn().unwrap();
            if !cancel {
                child.wait().unwrap();
            }
            let mut job = Job {
                child: Some(child),
                status: Status {
                    running: true,
                    repo: "org/m".into(),
                    file: Some("nested/q.gguf".into()),
                    expected_bytes: 123,
                    ..Status::default()
                },
                ..Job::default()
            };
            if cancel {
                job.cancel().unwrap();
            } else {
                job.refresh().unwrap();
            }
            assert!(!job.status.running);
            assert_eq!(job.status.retryable, retryable);
            if retryable && !cancel {
                assert!(
                    job.status.message.contains("Free disk space"),
                    "{}",
                    job.status.message
                );
            }
            assert_eq!(job.status.file.as_deref(), Some("nested/q.gguf"));
            assert_eq!(
                (&*job.status.repo, job.status.expected_bytes),
                ("org/m", 123)
            );
        }
    }

    #[test]
    fn lists_cached_model_repos_with_downloaded_sizes() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let blobs = dir.join("models--mlx-community--Qwen2.5-7B").join("blobs");
        std::fs::create_dir_all(&blobs).unwrap();
        std::fs::write(blobs.join("a"), [0u8; 10]).unwrap();
        std::fs::write(blobs.join("b.incomplete"), [0u8; 99]).unwrap();
        std::fs::create_dir_all(dir.join("datasets--x--y").join("blobs")).unwrap();
        std::fs::create_dir_all(dir.join("models--empty--repo").join("blobs")).unwrap();
        let snapshots = dir.join("models--org--GGUF/snapshots/revision/quants");
        std::fs::create_dir_all(&snapshots).unwrap();
        std::fs::write(snapshots.join("model.gguf"), [0u8; 8]).unwrap();
        std::fs::write(snapshots.join("other.gguf.incomplete"), [0u8; 3]).unwrap();
        #[cfg(unix)]
        {
            let normal = blobs.parent().unwrap().join("snapshots/revision");
            std::fs::create_dir_all(&normal).unwrap();
            std::os::unix::fs::symlink(blobs.join("a"), normal.join("weights")).unwrap();
        }
        let found = cached_models_in(dir).unwrap();
        assert_eq!(
            found,
            vec![
                CachedModel {
                    repo: "mlx-community/Qwen2.5-7B".into(),
                    bytes: 10,
                    files: vec![],
                },
                CachedModel {
                    repo: "org/GGUF".into(),
                    bytes: 8,
                    files: vec![snapshots::CachedFile {
                        revision: "revision".into(),
                        path: "quants/model.gguf".into(),
                        bytes: 8
                    }],
                },
            ]
        );
        assert!(cached_models_in(&dir.join("new-cache")).unwrap().is_empty());
        // A configured cache that is a regular file isn't an empty first-run cache.
        let invalid_cache = dir.join("not-a-directory");
        std::fs::write(&invalid_cache, b"not a cache").unwrap();
        assert!(
            cached_models_in(&invalid_cache)
                .unwrap_err()
                .contains("Cannot open")
        );
    }

    #[test]
    fn removes_only_a_cached_model_folder() {
        let dir = std::env::temp_dir().join(format!("dial-hub-rm-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let blobs = dir.join("models--org--Model-1").join("blobs");
        std::fs::create_dir_all(&blobs).unwrap();
        std::fs::write(blobs.join("a"), [0u8; 7]).unwrap();
        let keep = dir.join("models--org--Other").join("blobs");
        std::fs::create_dir_all(&keep).unwrap();
        std::fs::write(keep.join("b"), [0u8; 3]).unwrap();
        for bad in ["../x", "org", "org/../Other", "-x/y", "a/b/c"] {
            assert!(remove_cached_in(&dir, bad).is_err(), "{bad}");
        }
        assert!(remove_cached_in(&dir, "org/Missing").is_err());
        assert_eq!(remove_cached_in(&dir, "org/Model-1"), Ok(7));
        let left: Vec<String> = cached_models_in(&dir)
            .unwrap()
            .into_iter()
            .map(|m| m.repo)
            .collect();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(left, ["org/Other"]);
    }

    #[test]
    fn hub_cache_skips_relative_overrides_and_is_passed_to_the_download_helper() {
        let root = tempfile::tempdir().unwrap();
        let profile = root.path().join("profile");
        let home = root.path().join("home");
        let mut env = std::collections::HashMap::from([
            ("USERPROFILE", profile.clone()),
            ("HF_HUB_CACHE", "relative".into()),
            ("XDG_CACHE_HOME", "also-relative".into()),
        ]);
        let resolve = |env: &std::collections::HashMap<_, std::path::PathBuf>| {
            hub_cache_from(|k| env.get(k).map(|p| p.as_os_str().to_owned())).unwrap()
        };
        assert_eq!(resolve(&env), profile.join(".cache/huggingface/hub"));
        env.insert("HOME", home.clone());
        let cache = resolve(&env);
        assert_eq!(
            cache,
            (if cfg!(windows) { profile } else { home }).join(".cache/huggingface/hub")
        );
        let (cmd, _) = super::download_command(Path::new("hf"), &cache, "org/name", None).unwrap();
        assert!(
            cmd.get_envs()
                .any(|(k, v)| k == "HF_HUB_CACHE" && v == Some(cache.as_os_str()))
        );
    }

    #[cfg(unix)]
    #[test]
    fn run_bounded_kills_a_hanging_command_on_timeout() {
        let mut cmd = Command::new("/bin/sleep");
        cmd.arg("10");
        let err = run_bounded(cmd, Duration::from_millis(120)).unwrap_err();
        assert!(err.contains("timed out"), "{err}");
    }
    /// Lists the real cache: `cargo test -- --ignored real_hub_cache_has_models --nocapture`.
    #[test]
    #[ignore]
    fn real_hub_cache_has_models() {
        let found = cached_models_in(&hub_cache().expect("no cache dir")).unwrap();
        for m in &found {
            println!("CACHED {} {}", m.repo, m.bytes);
        }
        assert!(!found.is_empty());
    }
}
