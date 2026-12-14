//! Verified, Python-free sherpa-onnx setup. Publish each runtime and model together.
use super::prebuilt::{Asset, Format, Prebuilt};
use crate::{
    runtime::fingerprint::sha256_file,
    voice::{keyword, kokoro},
};
use anyhow::{Context, Result, ensure};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

// GitHub's release API publishes size and SHA-256 for each of these assets:
// https://api.github.com/repos/k2-fsa/sherpa-onnx/releases/tags/v1.12.39
macro_rules! runtime {
    ($platform:literal, $build:literal, $sha:literal) => {
        Asset {
            platform: $platform,
            url: concat!("https://github.com/k2-fsa/sherpa-onnx/releases/download/v1.12.39/sherpa-onnx-v1.12.39-", $build, ".tar.bz2"),
            sha256: $sha,
            format: Format::TarBz2,
        }
    };
}
pub(super) const RUNTIME: Prebuilt = Prebuilt {
    version: kokoro::VERSION,
    binary: kokoro::LIBRARY,
    assets: &[
        runtime!(
            "darwin-arm64",
            "osx-arm64-shared",
            "c32432a7929a1953c1e79bec7540ceaa65d8572522984d470eb6013b6a0ffb2f"
        ),
        runtime!(
            "darwin-x64",
            "osx-x64-shared",
            "588e84fb99949c16c723d23ba6d92c028a0b7f3726bc763b721a83d19a15a8a8"
        ),
        runtime!(
            "linux-x64",
            "linux-x64-shared",
            "a6c3ab358e26781f82cf7464461d68162d72dfc8110d4c1eeb1e2ac9e6cc8e6f"
        ),
        runtime!(
            "linux-arm64",
            "linux-aarch64-shared-cpu",
            "22eeb808ce01ecc4bf0ebfca5848c7540ac623d9e92592000496f156848caff1"
        ),
        runtime!(
            "win32-x64",
            "win-x64-shared-MT-Release",
            "faf9ede03fa62dd3252bd06d890e7c0d348cdf198beb682c03b36a9165013343"
        ),
        runtime!(
            "win32-arm64",
            "win-arm64-shared-MT-Release",
            "08c0a826791cbc61fe6b905bd8682e10707010e50789b64615f295f86ced7a0d"
        ),
    ],
};
const RUNTIME_BYTES: [u64; 6] = [
    25_848_179, 28_845_812, 26_753_041, 26_571_773, 23_270_427, 21_760_417,
];
// https://api.github.com/repos/k2-fsa/sherpa-onnx/releases/tags/tts-models
const MODEL_URL: &str = "https://github.com/k2-fsa/sherpa-onnx/releases/download/tts-models/kokoro-int8-en-v0_19.tar.bz2";
const MODEL_SHA256: &str = "c9f0dd393615805b0bab050c340834d5e684e732aec91c0e860cd30e982c08bd";
const MODEL_BYTES: u64 = 103_248_205;

// https://github.com/k2-fsa/sherpa-onnx/releases/download/kws-models/checksum.txt
const KWS_URL: &str = "https://github.com/k2-fsa/sherpa-onnx/releases/download/kws-models/sherpa-onnx-kws-zipformer-gigaspeech-3.3M-2024-01-01.tar.bz2";
const KWS_SHA256: &str = "f170013b4716e41b62b9bfd809687c207cef798ef9bc6534d524e17af9b6561a";
const KWS_BYTES: u64 = 17_626_723;

pub(crate) fn keyword_supported() -> bool {
    runtime_asset().is_some()
}

pub(super) fn keyword_preview(home: &Path) -> String {
    let Some((runtime, bytes)) = runtime_asset() else {
        return "No Hey Dial runtime for this platform.".into();
    };
    format!(
        "Local Hey Dial detector (GigaSpeech Zipformer and sherpa-onnx CPU runtime)\nDownloads about {} MB into {}. Both archives are SHA-256 checked.\n{}\n{}\nDoes not enable the microphone. Confirm with: /setup hey-dial yes",
        (bytes + KWS_BYTES).div_ceil(1_000_000),
        keyword::destination(home).display(),
        runtime.url,
        KWS_URL
    )
}

fn runtime_asset() -> Option<(&'static Asset, u64)> {
    let platform = super::prebuilt::current_platform()?;
    RUNTIME
        .assets
        .iter()
        .zip(RUNTIME_BYTES)
        .find(|(asset, _)| asset.platform == platform)
}

pub(super) fn preview(home: &Path) -> String {
    let Some((runtime, bytes)) = runtime_asset() else {
        return "Kokoro has no prebuilt runtime for this platform.".into();
    };
    format!(
        "Kokoro-82M English voice (Apache-2.0) and sherpa-onnx CPU runtime (Apache-2.0)\nDownloads about {} MB into {}. Both archives are SHA-256 checked.\n{}\n{}\nSynthesizes a short test phrase before selecting Kokoro for speech output; does not enable the microphone.",
        (MODEL_BYTES + bytes).div_ceil(1_000_000),
        kokoro::destination(home).display(),
        MODEL_URL,
        runtime.url
    )
}

fn unpack(
    url: &str,
    sha: &str,
    bytes: u64,
    archive: &Path,
    dest: &Path,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(&str),
) -> Result<()> {
    super::run::download_to(url, archive, bytes, cancel, progress)?;
    ensure!(
        fs::metadata(archive)?.len() == bytes && sha256_file(archive)? == sha,
        "sherpa-onnx archive size or SHA-256 mismatch: {url}"
    );
    ensure!(
        !cancel.load(Ordering::Acquire),
        "sherpa-onnx setup cancelled"
    );
    super::prebuilt::extract_tar_bz2(archive, dest)?;
    fs::remove_file(archive)?;
    Ok(())
}

pub(super) fn install(
    home: &Path,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(&str),
) -> Result<PathBuf> {
    install_model(home, cancel, progress, Model::Kokoro)
}

pub(crate) fn install_keyword(
    home: &Path,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(&str),
) -> Result<PathBuf> {
    install_model(home, cancel, progress, Model::Keyword)
}

enum Model {
    Kokoro,
    Keyword,
}

fn install_model(
    home: &Path,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(&str),
    kind: Model,
) -> Result<PathBuf> {
    let (name, dest, url, sha, bytes) = match kind {
        Model::Kokoro => (
            "Kokoro",
            kokoro::destination(home),
            MODEL_URL,
            MODEL_SHA256,
            MODEL_BYTES,
        ),
        Model::Keyword => (
            "Hey Dial",
            keyword::destination(home),
            KWS_URL,
            KWS_SHA256,
            KWS_BYTES,
        ),
    };
    ensure!(!cancel.load(Ordering::Acquire), "{name} setup cancelled");
    let (runtime, runtime_bytes) =
        runtime_asset().context("No prebuilt sherpa-onnx runtime for this platform")?;
    let parent = dest
        .parent()
        .context("Missing sherpa-onnx install directory")?;
    fs::create_dir_all(parent)?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(parent.join("setup.lock"))?;
    lock.try_lock()
        .map_err(std::io::Error::from)
        .with_context(|| format!("locking {name} setup"))?;
    let installed = match kind {
        Model::Kokoro => kokoro::installed(home),
        Model::Keyword => keyword::installed(home),
    };
    if let Some(root) = installed {
        return Ok(root);
    }
    let temp = tempfile::tempdir_in(parent)?;
    let root = temp.path().join("install");
    let model = root.join("model");
    let archive = temp.path().join("download");
    fs::create_dir_all(&model)?;
    progress("Downloading and verifying the sherpa-onnx runtime");
    unpack(
        runtime.url,
        runtime.sha256,
        runtime_bytes,
        &archive,
        &root,
        cancel,
        progress,
    )?;
    progress(&format!("Downloading and verifying the {name} model"));
    unpack(url, sha, bytes, &archive, &model, cancel, progress)?;
    ensure!(!cancel.load(Ordering::Acquire), "{name} setup cancelled");
    // Probe at the final path: sherpa-onnx remembers its first eSpeak data path. Keep
    // the old cache intact until staging is complete and restore it if the probe fails.
    let previous = temp.path().join("previous");
    let had_previous = dest.try_exists()?;
    if had_previous {
        fs::rename(&dest, &previous).context("moving incomplete sherpa-onnx setup")?;
    }
    let mut published = false;
    let result = (|| -> Result<()> {
        fs::rename(&root, &dest).context("moving sherpa-onnx into place")?;
        published = true;
        match kind {
            Model::Kokoro => {
                progress("Testing local Kokoro synthesis");
                kokoro::probe(&dest, &temp.path().join("probe.wav"), cancel)?;
            }
            Model::Keyword => {
                progress("Testing local Hey Dial recognition");
                keyword::Detector::probe(&dest)?;
            }
        }
        ensure!(!cancel.load(Ordering::Acquire), "{name} setup cancelled");
        fs::File::create_new(dest.join("verified"))?;
        Ok(())
    })();
    if let Err(error) = result {
        let rollback = (|| -> Result<()> {
            if published {
                fs::rename(&dest, &root)?;
            }
            if had_previous {
                fs::rename(&previous, &dest)?;
            }
            Ok(())
        })();
        if let Err(rollback) = rollback {
            let kept = temp.keep();
            return Err(error.context(format!(
                "Could not restore the previous {name} cache ({rollback}); staging kept at {}",
                kept.display()
            )));
        }
        return Err(error);
    }
    Ok(dest)
}
