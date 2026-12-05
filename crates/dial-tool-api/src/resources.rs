//! Shared resource claims so parallel tool dispatch avoids conflicting mutations.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClaimAccess {
    Read,
    Write,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResourceClaim {
    pub resource: String,
    pub access: ClaimAccess,
}

impl ResourceClaim {
    pub fn read(resource: impl Into<String>) -> Self {
        Self {
            resource: resource.into(),
            access: ClaimAccess::Read,
        }
    }

    pub fn write(resource: impl Into<String>) -> Self {
        Self {
            resource: resource.into(),
            access: ClaimAccess::Write,
        }
    }

    pub fn conflicts_with(&self, other: &Self) -> bool {
        self.resource == other.resource
            && (self.access == ClaimAccess::Write || other.access == ClaimAccess::Write)
    }
}
