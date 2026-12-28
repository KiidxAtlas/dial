//! Feature-domain RPC handlers (checks, collaboration, knowledge, peers, research, rule-authoring,
//! security, skills, training, workflows) grouped off the top level of `dial_app::rpc`.

pub(super) use super::{
    Config, ErrorCode, Layout, Sender, Session, check_keys, coded, decode_params, unknown_method,
};
#[cfg(test)]
pub(super) use super::{Envelope, Output, RequestError};

pub(in crate::rpc) mod checks;
pub(in crate::rpc) mod collaboration;
pub(in crate::rpc) mod knowledge;
pub(in crate::rpc) mod peers;
pub(in crate::rpc) mod research;
pub(crate) mod rule_author;
pub(in crate::rpc) mod security;
pub(in crate::rpc) mod skills;
pub(in crate::rpc) mod training;
pub(in crate::rpc) mod workflows;
