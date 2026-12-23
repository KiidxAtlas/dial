//! Tabular and structured-data document readers grouped off the top level of
//! `dial_tools::tools::fs::documents`.

pub(super) use super::{MAX_CONTENT, MAX_INPUT, archives, bounded, office, without_compression};

#[cfg(feature = "data-formats")]
pub(in crate::tools::fs::documents) mod columnar;
pub(in crate::tools::fs::documents) mod delimited;
pub(in crate::tools::fs::documents) mod json;
pub(in crate::tools::fs::documents) mod spreadsheet;
pub(in crate::tools::fs::documents) mod table;
pub(in crate::tools::fs::documents) mod table_view;
pub(in crate::tools::fs::documents) mod workbook;
