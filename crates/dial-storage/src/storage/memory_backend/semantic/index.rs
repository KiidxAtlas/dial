//! Semantic index spaces. The SQLite `model` key is opaque for versioned rows;
//! historical model-name keys are deliberately not looked up by semantic recall.
use super::{Embedder, Store};
use anyhow::{Result, ensure};
use sha2::{Digest, Sha256};
use std::time::Duration;

/// Fingerprint the execution route and settings, before a response supplies its dimension.
pub(super) fn fingerprint(embedder: &dyn Embedder) -> String {
    let fields = serde_json::json!([
        embedder.route(),
        embedder.model(),
        embedder.revision(),
        embedder.embedding_settings(),
    ]);
    format!(
        "embedding-space:v1:{:x}",
        Sha256::digest(fields.to_string())
    )
}

pub(super) fn vector_dimension(vectors: &[Vec<f32>], expected: usize) -> Result<usize> {
    ensure!(
        vectors.len() == expected,
        "embedding endpoint returned a different number of vectors"
    );
    let dimension = vectors.first().map_or(0, Vec::len);
    ensure!(dimension > 0, "embedding vector is empty");
    ensure!(
        vectors.iter().all(|vector| vector.len() == dimension),
        "embedding vectors have mixed dimensions"
    );
    ensure!(
        vectors.iter().flatten().all(|value| value.is_finite()),
        "embedding vector contains a non-finite value"
    );
    Ok(dimension)
}

#[derive(Clone)]
pub(super) struct Space {
    basis: String,
    dimension: usize,
}

impl Space {
    pub(super) fn key(&self, generation: u64) -> String {
        format!("{}:{}:{generation}", self.basis, self.dimension)
    }

    pub(super) fn key_for(&self, store: &Store) -> Result<String> {
        Ok(self.key(generation(store, &self.basis)?))
    }
}

fn generation_field(basis: &str) -> String {
    format!("{basis}:generation")
}

pub(super) fn generation(store: &Store, basis: &str) -> Result<u64> {
    Ok(store
        .meta(&generation_field(basis))?
        .map_or(Ok(0), |n| n.parse())?)
}

pub(super) fn rotate_generation(store: &mut Store, basis: &str) -> Result<()> {
    store.increment_meta(&generation_field(basis))
}

pub(super) struct IndexedEmbedder {
    pub(super) client: Box<dyn Embedder>,
    space: Option<Space>,
}

impl IndexedEmbedder {
    pub(super) fn new(client: Box<dyn Embedder>) -> Self {
        Self {
            client,
            space: None,
        }
    }

    pub(super) fn basis(&self) -> String {
        fingerprint(self.client.as_ref())
    }

    pub(super) fn space(&self, basis: &str) -> Option<&Space> {
        self.space.as_ref().filter(|space| space.basis == basis)
    }

    pub(super) fn embed(
        &mut self,
        basis: &str,
        inputs: &[String],
        budget: Option<Duration>,
    ) -> Result<(Space, Vec<Vec<f32>>)> {
        let vectors = match budget {
            Some(budget) => self.client.embed_within(inputs, budget),
            None => self.client.embed(inputs),
        }?;
        let dimension = vector_dimension(&vectors, inputs.len())?;
        ensure!(
            self.basis() == basis,
            "embedding route changed during the request"
        );
        if let Some(previous) = self.space(basis)
            && previous.dimension != dimension
        {
            self.space = None;
            anyhow::bail!(
                "embedding endpoint changed dimension; retry to begin using the new vector space"
            );
        }
        let space = Space {
            basis: basis.into(),
            dimension,
        };
        self.space = Some(space.clone());
        Ok((space, vectors))
    }
}
