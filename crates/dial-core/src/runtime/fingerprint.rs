//! Streaming file identity for immutable artifacts and reproducible build/run manifests.
use anyhow::{Context, Result};
use sha2::{Digest, Sha256};
use std::{fs, io::Read, path::Path};

/// Stream an `io::copy` source or serializer directly into a running digest.
pub struct Sha256Writer<'a>(pub &'a mut Sha256);

impl std::io::Write for Sha256Writer<'_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.update(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Streams `reader` through SHA-256 and returns the lowercase hex digest.
pub fn sha256_reader(reader: &mut impl Read) -> std::io::Result<String> {
    let mut digest = Sha256::new();
    std::io::copy(reader, &mut Sha256Writer(&mut digest))?;
    Ok(crate::hex(&digest.finalize()))
}

/// Streams a file through SHA-256 and returns the lowercase hex digest. An open failure names the path.
pub fn sha256_file(path: &Path) -> Result<String> {
    let mut file = fs::File::open(path).with_context(|| format!("reading {}", path.display()))?;
    Ok(sha256_reader(&mut file)?)
}

/// Identity of the exact bytes an observation engine consumed, rather than a later reread.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Observation {
    pub path: std::path::PathBuf,
    pub sha256: String,
    pub bytes: usize,
}
impl Observation {
    pub fn text(path: &Path, text: &str) -> Self {
        Self {
            path: path.to_owned(),
            sha256: crate::sha256_hex(text.as_bytes()),
            bytes: text.len(),
        }
    }
}
