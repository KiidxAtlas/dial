//! Local model format detection, runtime selection, fit scoring, sampling, and server control
//! grouped off the top level of `dial_llm::llm`. Public module paths remain re-exported from
//! `dial_llm::llm`.

pub mod local_evidence;
pub mod local_fit;
pub mod local_format;
pub mod local_hints;
pub mod local_runtime;
pub mod local_sampling;
pub mod local_server;
