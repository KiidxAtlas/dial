//! Tool-call dialect projection, offer rewriting, markup healing, text lifting, and JSON/argument
//! repair grouped off the top level of `dial_llm::llm`. Public module paths remain re-exported
//! from `dial_llm::llm`.

pub mod json_repair;
pub(in crate::llm) mod markup;
pub(in crate::llm) mod text_tool_calls;
pub mod tool_dialect;
pub mod tool_offer;
pub mod tool_repair;
