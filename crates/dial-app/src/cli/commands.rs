//! Standalone CLI subcommand handlers grouped off the top level of `dial_app::cli`.
//! Public module paths remain re-exported from `dial_app::cli`.

pub(super) use super::table;

pub mod annotate;
pub mod anonymize;
pub mod browser_relay;
pub mod commit;
pub mod config_models;
pub mod edit_bench;
pub mod gc;
pub mod images;
pub mod lsp;
pub mod models_recommend;
