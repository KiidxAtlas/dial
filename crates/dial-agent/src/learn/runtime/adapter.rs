//! Identity of a LoRA adapter on disk.

use crate::{config::types::Version, storage::store::Store};
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{fs, io::Read, path::Path};

pub fn verify_adapter(store: &Store, version: &Version) -> Result<()> {
    if let Some(path) = &version.adapter {
        let expected = store
            .get_meta(&format!("adapter_digest:{}", version.id))?
            .context("adapter integrity record missing")?;
        ensure!(
            adapter_digest(path)? == expected,
            "adapter integrity check failed for version {}",
            version.id
        );
    }
    Ok(())
}

pub fn adapter_digest(path: &Path) -> Result<String> {
    let mut digest = Sha256::new();
    let weights_name = if path.join("adapters.safetensors").exists() {
        "adapters.safetensors"
    } else if path.join("adapter_model.safetensors").exists() {
        "adapter_model.safetensors"
    } else {
        "adapters.safetensors"
    };
    for name in ["adapter_config.json", weights_name] {
        let file = path.join(name);
        ensure!(
            fs::symlink_metadata(&file)?.file_type().is_file(),
            "adapter artifact must be a regular file"
        );
        digest.update(name.as_bytes());
        let mut reader = fs::File::open(file)?;
        let mut buffer = [0u8; 65536];
        loop {
            let count = reader.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            digest.update(&buffer[..count]);
        }
    }
    Ok(dial_core::hex(&digest.finalize()))
}
