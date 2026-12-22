//! Container, binary, mail, office, and metadata document readers grouped off the top level of
//! `dial_tools::tools::fs::documents`.

#[cfg(not(feature = "data-formats"))]
pub(super) use super::not_built;
pub(super) use super::{MAX_CONTENT, bounded, text};

pub(in crate::tools::fs::documents) mod archives;
pub(in crate::tools::fs::documents) mod binary_data;
pub(in crate::tools::fs::documents) mod certificate;
pub(in crate::tools::fs::documents) mod epub;
#[cfg(feature = "data-formats")]
pub(in crate::tools::fs::documents) mod executable;
pub(in crate::tools::fs::documents) mod mail;
pub(in crate::tools::fs::documents) mod office;
pub(in crate::tools::fs::documents) mod opendocument;
pub(in crate::tools::fs::documents) mod property_list;
