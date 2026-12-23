//! Model, selection, modality, and tuning configuration sections grouped off the top level of
//! `dial_llm::config`. Public module paths remain re-exported from `dial_llm::config`.

pub(super) use super::{Config, laya, omni, paths, types};

pub mod adaptive;
pub mod embeddings;
pub mod image;
pub mod preparation;
pub mod selection;
pub mod session_models;
pub mod thinking;
pub mod vision;
pub mod voice;
pub mod weights;
