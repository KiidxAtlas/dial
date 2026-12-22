//! Reuse the supervised MLX-VLM embedding worker for local text embeddings.
use super::{Embedder, EmbeddingWire, HttpEmbedder, whole_seconds_left};
use crate::llm::server::ModelServer;
use anyhow::{Context, Result, ensure};
use parking_lot::Mutex;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, LazyLock, Weak, atomic::AtomicBool};
use std::time::{Duration, Instant};

#[cfg(target_os = "macos")]
mod shared;

// Keep the supervising handle local. Only the owner may stop the child.
#[derive(Default)]
struct Worker {
    server: Option<ModelServer>,
    #[cfg(target_os = "macos")]
    owner: Option<shared::Owner>,
}
type Workers = HashMap<(PathBuf, PathBuf, String, String), Weak<Mutex<Worker>>>;
static WORKERS: LazyLock<Mutex<Workers>> = LazyLock::new(|| Mutex::new(HashMap::new()));

pub(super) struct LocalEmbedder {
    model: String,
    python: PathBuf,
    timeout_secs: u64,
    worker: Arc<Mutex<Worker>>,
    #[cfg(target_os = "macos")]
    socket: Option<PathBuf>,
    revision: Option<String>,
    artifact_stamp: String,
}

impl LocalEmbedder {
    pub(super) fn new(
        model: String,
        python: PathBuf,
        user_dir: PathBuf,
        timeout_secs: u64,
    ) -> Self {
        let path = std::path::Path::new(&model);
        let canonical = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        let revision = snapshot_revision(&canonical);
        let artifact_stamp = artifact_stamp(&canonical);
        #[cfg(target_os = "macos")]
        let socket = shared::socket_path(&user_dir, &python, &model, &artifact_stamp);
        let mut workers = WORKERS.lock();
        workers.retain(|_, worker| worker.strong_count() > 0);
        let slot = workers
            .entry((
                user_dir,
                python.clone(),
                model.clone(),
                artifact_stamp.clone(),
            ))
            .or_default();
        let worker = slot.upgrade().unwrap_or_else(|| {
            let worker = Arc::new(Mutex::new(Worker::default()));
            *slot = Arc::downgrade(&worker);
            worker
        });
        Self {
            model,
            python,
            timeout_secs,
            worker,
            #[cfg(target_os = "macos")]
            socket,
            revision,
            artifact_stamp,
        }
    }
}

/// HF snapshots use immutable commit IDs. Do not claim an immutable revision for a mutable path.
fn snapshot_revision(path: &std::path::Path) -> Option<String> {
    let file = path.file_name()?.to_str()?;
    (path.parent()?.file_name()? == "snapshots"
        && file.len() == 40
        && file.bytes().all(|byte| byte.is_ascii_hexdigit()))
    .then(|| file.to_owned())
}

/// Also track bounded, cheap metadata for weights and configuration: mutable local folders can
/// change in place, but hashing gigabytes on each memory backend open is not acceptable.
fn artifact_stamp(path: &std::path::Path) -> String {
    let mut digest = Sha256::new();
    digest.update(path.as_os_str().as_encoded_bytes());
    for dir in [path.to_path_buf(), path.join("1_Pooling")] {
        if let Ok(entries) = std::fs::read_dir(&dir) {
            let mut files: Vec<_> = entries.take(512).filter_map(Result::ok).collect();
            files.sort_unstable_by_key(|entry| entry.file_name());
            for entry in files {
                if let Ok(meta) = std::fs::metadata(entry.path())
                    && meta.is_file()
                {
                    digest.update(entry.file_name().as_encoded_bytes());
                    digest.update(meta.len().to_le_bytes());
                    if let Some(modified) = meta
                        .modified()
                        .ok()
                        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                    {
                        digest.update(modified.as_nanos().to_le_bytes());
                    }
                }
            }
        }
    }
    dial_core::hex(&digest.finalize())
}

impl Embedder for LocalEmbedder {
    fn model(&self) -> &str {
        &self.model
    }

    fn route(&self) -> String {
        format!(
            "mlx\n{}\n{}\n{}",
            self.python.display(),
            self.model,
            self.artifact_stamp
        )
    }

    fn revision(&self) -> Option<String> {
        self.revision.clone()
    }

    fn embedding_settings(&self) -> &'static str {
        "mlx-vlm:v1;pooling=runtime-default;normalization=unchanged"
    }

    fn embed(&mut self, inputs: &[String]) -> Result<Vec<Vec<f32>>> {
        self.embed_within(inputs, Duration::from_secs(self.timeout_secs))
    }

    fn embed_within(&mut self, inputs: &[String], budget: Duration) -> Result<Vec<Vec<f32>>> {
        let budget = budget.min(Duration::from_secs(self.timeout_secs));
        let cancel = Arc::new(AtomicBool::new(false));
        let deadline = Instant::now() + budget;
        let _guard = super::super::DeadlineGuard::start(budget, cancel.clone());
        self.embed_until(inputs, deadline, cancel)
    }

    fn embed_until(
        &mut self,
        inputs: &[String],
        deadline: Instant,
        cancel: Arc<AtomicBool>,
    ) -> Result<Vec<Vec<f32>>> {
        if inputs.is_empty() {
            return Ok(Vec::new());
        }
        let deadline = deadline.min(Instant::now() + Duration::from_secs(self.timeout_secs));
        let remaining = || deadline.saturating_duration_since(Instant::now());
        let mut worker = loop {
            ensure!(
                !cancel.load(std::sync::atomic::Ordering::Relaxed) && !remaining().is_zero(),
                "cancelled or timed out waiting for the MLX embedding worker"
            );
            if let Some(worker) = self
                .worker
                .try_lock_for(remaining().min(Duration::from_millis(50)))
            {
                break worker;
            }
        };
        ensure!(!remaining().is_zero(), "no time left for MLX embeddings");
        if worker
            .server
            .as_ref()
            .is_none_or(|server| !server.is_running())
        {
            worker.server = None;
            #[cfg(target_os = "macos")]
            let mut pending = worker.owner.take();
            #[cfg(target_os = "macos")]
            if pending.is_none()
                && let Some(path) = &self.socket
            {
                match shared::elect(path, &self.worker, deadline, &cancel)? {
                    shared::Role::Client(stream) => {
                        drop(worker);
                        return shared::request(stream, inputs, deadline, &cancel);
                    }
                    shared::Role::Owner(owner) => pending = Some(owner),
                    shared::Role::Private => {}
                }
            }
            // A short recall must not repeatedly spawn and kill a cold worker. Background
            // indexing or an explicit search with a full budget can warm it.
            ensure!(
                remaining() >= Duration::from_secs(3),
                "MLX embedding model is not loaded yet"
            );
            worker.server = Some(
                ModelServer::start_embedding(
                    &self.python,
                    &self.model,
                    whole_seconds_left(deadline),
                    Some(cancel.clone()),
                    None,
                )
                .context("starting the local MLX embedding model")?,
            );
            #[cfg(target_os = "macos")]
            {
                worker.owner = pending;
            }
        }
        let server = worker
            .server
            .as_ref()
            .context("MLX embedding worker is missing")?;
        infer(server, inputs, deadline, cancel)
    }
}

fn infer(
    server: &ModelServer,
    inputs: &[String],
    deadline: Instant,
    cancel: Arc<AtomicBool>,
) -> Result<Vec<Vec<f32>>> {
    ensure!(
        Instant::now() < deadline && server.is_running(),
        "MLX embedding worker unavailable or timed out"
    );
    HttpEmbedder {
        url: format!("{}/v1/embeddings", server.base_url()),
        wire: EmbeddingWire::OpenAi,
        model: server.request_model().to_owned(),
        token: None,
        headers: Vec::new(),
        timeout_secs: whole_seconds_left(deadline),
        revision_scope: None,
        autostart: None,
    }
    .attempt(inputs, whole_seconds_left(deadline), Some(cancel))
}
