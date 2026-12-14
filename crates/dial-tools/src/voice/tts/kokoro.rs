//! Kokoro synthesis through the pinned sherpa-onnx C ABI. Reply text stays in-process.
use anyhow::{Context, Result, ensure};
use std::{
    cell::RefCell,
    ffi::{CString, c_char, c_void},
    path::{Path, PathBuf},
    ptr::NonNull,
    sync::atomic::{AtomicBool, Ordering},
};

pub(crate) const VERSION: &str = "1.12.39";
pub(crate) const LIBRARY: &str = if cfg!(windows) {
    "lib/sherpa-onnx-c-api.dll"
} else if cfg!(target_os = "macos") {
    "lib/libsherpa-onnx-c-api.dylib"
} else {
    "lib/libsherpa-onnx-c-api.so"
};
const MODEL: &str = "model/model.int8.onnx";
const VOICES: &str = "model/voices.bin";
const TOKENS: &str = "model/tokens.txt";
const ESPEAK: &str = "model/espeak-ng-data";

pub(crate) fn destination(home: &Path) -> PathBuf {
    crate::config::paths::tools_dir(home)
        .join("kokoro")
        .join(format!("{VERSION}-en-v0_19-int8"))
}

pub(crate) fn installed(home: &Path) -> Option<PathBuf> {
    let root = destination(home);
    (root.join("verified").is_file() && complete(&root)).then_some(root)
}

pub(crate) fn complete(root: &Path) -> bool {
    [
        MODEL,
        VOICES,
        TOKENS,
        LIBRARY,
        "model/espeak-ng-data/phontab",
        "model/espeak-ng-data/phonindex",
        "model/espeak-ng-data/phondata",
        "model/espeak-ng-data/intonations",
        "model/espeak-ng-data/en_dict",
    ]
    .iter()
    .all(|name| {
        root.join(name)
            .metadata()
            .is_ok_and(|m| m.is_file() && m.len() > 0)
    })
}

// Layouts pinned to sherpa-onnx v1.12.39 c-api/c-api.h. Unused model fields are
// null/zero (the C API's defaults); their order and types are still part of the ABI.
#[repr(C)]
struct Vits([*const c_char; 4], [f32; 3], *const c_char);
#[repr(C)]
struct Matcha([*const c_char; 5], [f32; 2], *const c_char);
#[repr(C)]
struct Kokoro([*const c_char; 4], f32, [*const c_char; 3]);
#[repr(C)]
struct Kitten([*const c_char; 4], f32);
#[repr(C)]
struct Zipvoice([*const c_char; 6], [f32; 4]);
#[repr(C)]
struct Pocket([*const c_char; 7], i32);
#[repr(C)]
struct Supertonic([*const c_char; 7]);
#[repr(C)]
struct Model {
    vits: Vits,
    num_threads: i32,
    debug: i32,
    provider: *const c_char,
    matcha: Matcha,
    kokoro: Kokoro,
    kitten: Kitten,
    zipvoice: Zipvoice,
    pocket: Pocket,
    supertonic: Supertonic,
}
#[repr(C)]
struct Config {
    model: Model,
    rule_fsts: *const c_char,
    max_num_sentences: i32,
    rule_fars: *const c_char,
    silence_scale: f32,
}
#[repr(C)]
struct Audio {
    samples: *const f32,
    n: i32,
    sample_rate: i32,
}

type Callback = unsafe extern "C" fn(*const f32, i32, f32, *mut c_void) -> i32;
type Generate = unsafe extern "C" fn(
    *const c_void,
    *const c_char,
    i32,
    f32,
    Callback,
    *mut c_void,
) -> *mut Audio;
type Destroy = unsafe extern "C" fn(*const c_void);
type DestroyAudio = unsafe extern "C" fn(*const Audio);

struct Engine {
    handle: NonNull<c_void>,
    destroy: Destroy,
    generate: Generate,
    destroy_audio: DestroyAudio,
    _library: libloading::Library,
}

impl Drop for Engine {
    fn drop(&mut self) {
        // SAFETY: This handle came from this library's constructor and is uniquely owned.
        unsafe { (self.destroy)(self.handle.as_ptr()) };
    }
}

/// sherpa-onnx appends `/phontab` and other names to the data directory. Win32 does not
/// normalize forward slashes in extended-length paths, so give the C runtime ordinary paths.
pub(crate) fn sherpa_path(path: &Path) -> Result<CString> {
    let text = path
        .to_str()
        .context("sherpa-onnx requires a UTF-8 model path")?;
    #[cfg(windows)]
    let text = windows_sherpa_path(text);
    Ok(CString::new(text.as_bytes())?)
}

#[cfg(any(windows, test))]
fn windows_sherpa_path(text: &str) -> std::borrow::Cow<'_, str> {
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{rest}").into();
    }
    if let Some(rest) = text.strip_prefix(r"\\?\")
        && rest.as_bytes().get(1) == Some(&b':')
    {
        return rest.into();
    }
    text.into()
}

pub(crate) fn load_runtime(root: &Path) -> Result<libloading::Library> {
    let path = root.join(LIBRARY).canonicalize()?;
    // SAFETY: Only called on a verified, private sherpa-onnx install.
    unsafe {
        #[cfg(windows)]
        return Ok(libloading::os::windows::Library::load_with_flags(
            &path,
            0x100 | 0x800, // DLL directory and system32 only
        )?
        .into());
        #[cfg(not(windows))]
        Ok(libloading::Library::new(path)?)
    }
}

impl Engine {
    fn open(root: &Path) -> Result<Self> {
        ensure!(complete(root), "Kokoro installation is incomplete");
        let library = load_runtime(root)?;
        let paths = [MODEL, VOICES, TOKENS, ESPEAK].map(|part| sherpa_path(&root.join(part)));
        let [model, voices, tokens, espeak] = paths;
        let paths = [model?, voices?, tokens?, espeak?];
        // SAFETY: The config consists only of nullable C pointers, floats and integers.
        let mut config: Config = unsafe { std::mem::zeroed() };
        config.model.kokoro.0 = paths.each_ref().map(|p| p.as_ptr());
        config.model.num_threads =
            std::thread::available_parallelism().map_or(1, |n| n.get().min(4) as i32);
        // SAFETY: The absolute path is inside Dial's private, version-pinned installation.
        // Symbol signatures match that release's header and remain valid while the library is held.
        unsafe {
            let create = library.get::<unsafe extern "C" fn(*const Config) -> *mut c_void>(
                b"SherpaOnnxCreateOfflineTts\0",
            )?;
            let destroy = *library.get::<Destroy>(b"SherpaOnnxDestroyOfflineTts\0")?;
            let generate = *library
                .get::<Generate>(b"SherpaOnnxOfflineTtsGenerateWithProgressCallbackWithArg\0")?;
            let destroy_audio =
                *library.get::<DestroyAudio>(b"SherpaOnnxDestroyOfflineTtsGeneratedAudio\0")?;
            let handle =
                NonNull::new(create(&config)).context("sherpa-onnx could not load Kokoro")?;
            Ok(Self {
                handle,
                destroy,
                generate,
                destroy_audio,
                _library: library,
            })
        }
    }

    fn synthesize(&self, text: &str, speed: f32, output: &Path, cancel: &AtomicBool) -> Result<()> {
        ensure!(
            !cancel.load(Ordering::Acquire),
            "Kokoro synthesis cancelled"
        );
        let text = CString::new(text.replace('\0', " "))?;
        // SAFETY: Generation and the callbacks finish synchronously. The handle, text and
        // cancellation flag remain alive throughout; the callback only reads the atomic flag.
        let audio = unsafe {
            (self.generate)(
                self.handle.as_ptr(),
                text.as_ptr(),
                0,
                speed,
                keep_going,
                std::ptr::from_ref(cancel).cast_mut().cast(),
            )
        };
        let audio = NonNull::new(audio).context("Kokoro returned no audio")?;
        // SAFETY: The library returned an owned audio object and guarantees `n` samples until freed.
        let result = unsafe {
            let data = audio.as_ref();
            if cancel.load(Ordering::Acquire) {
                Err(anyhow::anyhow!("Kokoro synthesis cancelled"))
            } else if data.samples.is_null()
                || !(0 < data.n && data.n <= 24_000 * 600)
                || data.sample_rate != 24_000
            {
                Err(anyhow::anyhow!("Kokoro returned invalid audio"))
            } else {
                let samples = std::slice::from_raw_parts(data.samples, data.n as usize);
                std::fs::write(
                    output,
                    crate::voice::wav::encode_pcm16(samples, data.sample_rate as u32),
                )
                .map_err(Into::into)
            }
        };
        // SAFETY: `audio` is no longer borrowed and belongs to this library.
        unsafe { (self.destroy_audio)(audio.as_ptr()) };
        result
    }
}

unsafe extern "C" fn keep_going(_: *const f32, _: i32, _: f32, arg: *mut c_void) -> i32 {
    // SAFETY: `arg` is the live AtomicBool passed by the synchronous caller above.
    i32::from(!unsafe { &*arg.cast::<AtomicBool>() }.load(Ordering::Acquire))
}

thread_local! {
    // The existing playback worker owns all sentences for a reply. Reuse its loaded model,
    // without sharing an FFI handle across threads or retaining weights after the worker exits.
    static ENGINE: RefCell<Option<(PathBuf, Engine)>> = const { RefCell::new(None) };
}

pub(crate) fn synthesize(
    root: &Path,
    text: &str,
    speed: f32,
    output: &Path,
    cancel: &AtomicBool,
) -> Result<()> {
    ENGINE.with_borrow_mut(|engine| {
        ensure!(
            !cancel.load(Ordering::Acquire),
            "Kokoro synthesis cancelled"
        );
        if engine.as_ref().is_none_or(|(path, _)| path != root) {
            *engine = Some((
                root.to_path_buf(),
                Engine::open(root).context("loading the local Kokoro runtime")?,
            ));
        }
        engine
            .as_ref()
            .expect("opened above")
            .1
            .synthesize(text, speed, output, cancel)
    })
}

pub(crate) fn probe(root: &Path, output: &Path, cancel: &AtomicBool) -> Result<()> {
    Engine::open(root)?.synthesize("Kokoro is ready.", 1.0, output, cancel)
}

#[cfg(test)]
mod tests;
