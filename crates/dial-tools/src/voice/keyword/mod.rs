//! Standby-only streaming “Hey Dial” recognition. One CPU model per listener;
//! each candidate gets an independent stream, never shared across utterances.
use super::kokoro::{LIBRARY, VERSION, load_runtime, sherpa_path};
use crate::setup::deps;
use anyhow::{Context, Result, ensure};
use std::{
    ffi::{CStr, c_char, c_void},
    path::{Path, PathBuf},
    ptr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver},
    },
    time::{Duration, Instant},
};

const FILES: [&str; 4] = [
    "model/encoder-epoch-12-avg-2-chunk-16-left-64.int8.onnx",
    "model/decoder-epoch-12-avg-2-chunk-16-left-64.int8.onnx",
    "model/joiner-epoch-12-avg-2-chunk-16-left-64.int8.onnx",
    "model/tokens.txt",
];

pub(crate) fn destination(home: &Path) -> PathBuf {
    crate::config::paths::tools_dir(home)
        .join("hey-dial")
        .join(format!("{VERSION}-gigaspeech-20240101"))
}

pub(crate) fn installed(home: &Path) -> Option<PathBuf> {
    let root = destination(home);
    (root.join("verified").is_file() && complete(&root)).then_some(root)
}

/// Keep standby on local STT while the verified detector is being provisioned.
pub(crate) fn prepare(home: &Path, abort: &Arc<AtomicBool>) -> Option<Receiver<PathBuf>> {
    if cfg!(test) || !deps::keyword_supported() {
        return None;
    }
    prepare_with(home, abort, |home, abort| {
        deps::install_keyword(home, abort, &mut |_| {})
    })
}

fn prepare_with(
    home: &Path,
    abort: &Arc<AtomicBool>,
    install: impl FnOnce(&Path, &AtomicBool) -> Result<PathBuf> + Send + 'static,
) -> Option<Receiver<PathBuf>> {
    if abort.load(Ordering::Acquire) || installed(home).is_some() {
        return None;
    }
    let home = home.to_owned();
    let abort = Arc::clone(abort);
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("dial-hey-dial-setup".into())
        .spawn(move || {
            // Only workers wait. A restarted listener can reuse the first one's result
            // or retry a cancelled install without racing the installer's file lock.
            static FAILED: Mutex<Option<(PathBuf, Instant)>> = Mutex::new(None);
            let Ok(mut failed) = FAILED.lock() else {
                return;
            };
            if abort.load(Ordering::Acquire) {
                return;
            }
            if let Some(root) = installed(&home) {
                let _ = tx.send(root);
                return;
            }
            // Don't retry a broken download on every standby restart.
            if failed.as_ref().is_some_and(|(path, when)| {
                path == &home && when.elapsed() < Duration::from_secs(300)
            }) {
                return;
            }
            let result = install(&home, &abort);
            if !abort.load(Ordering::Acquire) {
                match result {
                    Ok(root) => {
                        let _ = tx.send(root);
                    }
                    Err(_) => *failed = Some((home, Instant::now())),
                }
            }
        })
        .ok()?;
    Some(rx)
}

#[cfg(test)]
mod tests;

fn complete(root: &Path) -> bool {
    FILES.into_iter().chain([LIBRARY]).all(|file| {
        root.join(file)
            .metadata()
            .is_ok_and(|m| m.is_file() && m.len() > 0)
    })
}

// sherpa-onnx v1.12.39 c-api/c-api.h. Keep unused model slots for ABI alignment.
type Str = *const c_char;
type Handle = *const c_void;
#[repr(C)]
struct OnlineModel {
    transducer: [Str; 3],
    paraformer: [Str; 2],
    zipformer_ctc: Str,
    tokens: Str,
    threads: i32,
    provider: Str,
    debug: i32,
    model_type: Str,
    unit: Str,
    vocab: Str,
    tokens_buf: Str,
    tokens_size: i32,
    nemo_ctc: Str,
    tone_ctc: Str,
}
#[repr(C)]
struct Config {
    features: [i32; 2],
    model: OnlineModel,
    paths: i32,
    blanks: i32,
    score: f32,
    threshold: f32,
    file: Str,
    keywords: Str,
    size: i32,
}
#[repr(C)]
struct Detection {
    keyword: Str,
    tokens: Str,
    token_array: *const Str,
    count: i32,
    timestamps: *const f32,
    start: f32,
    json: Str,
}

pub(crate) struct Detector {
    _library: libloading::Library,
    model: Handle,
    stream: Handle,
    destroy: unsafe extern "C" fn(Handle),
    create_stream: unsafe extern "C" fn(Handle) -> Handle,
    destroy_stream: unsafe extern "C" fn(Handle),
    accept: unsafe extern "C" fn(Handle, i32, *const f32, i32),
    ready: unsafe extern "C" fn(Handle, Handle) -> i32,
    decode: unsafe extern "C" fn(Handle, Handle),
    result: unsafe extern "C" fn(Handle, Handle) -> *const Detection,
    free: unsafe extern "C" fn(*const Detection),
    fed: usize,
    hit: Option<(f32, f32)>,
}

impl Detector {
    pub(crate) fn open(root: &Path) -> Result<Self> {
        ensure!(complete(root), "incomplete Hey Dial model");
        let lib = load_runtime(root)?;
        let [enc, dec, join, tokens] = FILES.map(|name| sherpa_path(&root.join(name)));
        let paths = [enc?, dec?, join?];
        let tokens = tokens?;
        let keywords = c"▁HE Y ▁DI AL @hey_dial\n";
        // SAFETY: null pointers and zero numeric fields are the API defaults.
        let mut cfg: Config = unsafe { std::mem::zeroed() };
        cfg.features = [16000, 80];
        cfg.model.transducer = paths.each_ref().map(|s| s.as_ptr());
        cfg.model.tokens = tokens.as_ptr();
        cfg.model.threads = 1;
        cfg.paths = 4;
        cfg.blanks = 1;
        cfg.score = 2.0;
        cfg.threshold = 0.2;
        cfg.keywords = keywords.as_ptr();
        cfg.size = keywords.count_bytes() as i32;
        // SAFETY: pinned C signatures; the library outlives both handles and
        // the constructor copies the configuration while all strings are live.
        unsafe {
            let version = lib.get::<unsafe extern "C" fn() -> Str>(b"SherpaOnnxGetVersionStr")?();
            ensure!(
                !version.is_null() && CStr::from_ptr(version).to_bytes() == VERSION.as_bytes(),
                "incompatible sherpa-onnx version"
            );
            let create = *lib.get::<unsafe extern "C" fn(*const Config) -> Handle>(
                b"SherpaOnnxCreateKeywordSpotter",
            )?;
            let mut detector = Self {
                destroy: *lib.get(b"SherpaOnnxDestroyKeywordSpotter")?,
                create_stream: *lib.get(b"SherpaOnnxCreateKeywordStream")?,
                destroy_stream: *lib.get(b"SherpaOnnxDestroyOnlineStream")?,
                accept: *lib.get(b"SherpaOnnxOnlineStreamAcceptWaveform")?,
                ready: *lib.get(b"SherpaOnnxIsKeywordStreamReady")?,
                decode: *lib.get(b"SherpaOnnxDecodeKeywordStream")?,
                result: *lib.get(b"SherpaOnnxGetKeywordResult")?,
                free: *lib.get(b"SherpaOnnxDestroyKeywordResult")?,
                _library: lib,
                model: create(&cfg),
                stream: ptr::null(),
                fed: 0,
                hit: None,
            };
            ensure!(!detector.model.is_null(), "could not load Hey Dial model");
            detector.start().context("could not open Hey Dial stream")?;
            Ok(detector)
        }
    }

    fn start(&mut self) -> Option<()> {
        if self.stream.is_null() {
            // SAFETY: the listener exclusively owns the live model.
            self.stream = unsafe { (self.create_stream)(self.model) };
        }
        (!self.stream.is_null()).then_some(())
    }

    pub(super) fn reset(&mut self) {
        if !self.stream.is_null() {
            // SAFETY: each successful stream creation is paired with one destroy.
            unsafe { (self.destroy_stream)(self.stream) };
            self.stream = ptr::null();
        }
        self.fed = 0;
        self.hit = None;
    }

    pub(crate) fn probe(root: &Path) -> Result<()> {
        let mut detector = Self::open(root)?;
        detector.update(&[0.0; 16000]);
        ensure!(detector.hit.is_none(), "Hey Dial triggered on silence");
        Ok(())
    }

    /// Feed only the new suffix of the gated segment (including its pre-roll).
    pub(super) fn update(&mut self, segment: &[f32]) {
        if self.hit.is_some() || segment.len() <= self.fed || self.start().is_none() {
            return;
        }
        let samples = &segment[self.fed..];
        self.fed = segment.len();
        // SAFETY: bounded 16 kHz frames are copied synchronously. Result fields
        // belong to the native result and are read only before its destruction.
        unsafe {
            (self.accept)(self.stream, 16000, samples.as_ptr(), samples.len() as i32);
            while (self.ready)(self.model, self.stream) != 0 {
                (self.decode)(self.model, self.stream);
                let raw = (self.result)(self.model, self.stream);
                if let Some(r) = raw.as_ref() {
                    if r.count == 4
                        && !r.timestamps.is_null()
                        && !r.keyword.is_null()
                        && CStr::from_ptr(r.keyword) == c"hey_dial"
                    {
                        self.hit = Some((*r.timestamps, *r.timestamps.add(3)));
                    }
                    (self.free)(raw);
                }
                if self.hit.is_some() {
                    break;
                }
            }
        }
    }

    /// “Hey Dial” opened this utterance, whether or not a request follows it.
    pub(super) fn leading(&self, onset: f32) -> bool {
        self.hit.is_some_and(|(first, _)| first <= onset + 0.24)
    }

    /// A keyword inside a sentence or followed by more speech must go to STT.
    pub(super) fn bare_address(&self, onset: f32, end: f32) -> bool {
        self.hit
            .is_some_and(|(first, last)| first <= onset + 0.24 && end <= last + 0.24)
    }
}

impl Drop for Detector {
    fn drop(&mut self) {
        self.reset();
        if !self.model.is_null() {
            // SAFETY: stream is gone, library is still held, model uniquely owned.
            unsafe { (self.destroy)(self.model) };
        }
    }
}
