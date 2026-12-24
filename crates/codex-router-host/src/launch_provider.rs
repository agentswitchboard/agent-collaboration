//! The provider identity and capabilities selected for one Host launch.
use acp_provider_adapters::CustomAcpExtras;
use collaboration_protocol::{CustomAgentId, CustomAgentName, ProviderKind, ProviderProgram};
use std::collections::BTreeSet;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum LaunchProvider {
    BuiltIn(ProviderKind),
    Custom {
        id: CustomAgentId,
        name: CustomAgentName,
        safe_modes: BTreeSet<String>,
        extras: CustomAcpExtras,
    },
}

impl LaunchProvider {
    #[must_use]
    pub const fn built_in(&self) -> Option<ProviderKind> {
        match self {
            Self::BuiltIn(kind) => Some(*kind),
            Self::Custom { .. } => None,
        }
    }
    pub(crate) fn program(&self) -> ProviderProgram {
        match self {
            Self::BuiltIn(kind) => ProviderProgram::BuiltIn(*kind),
            Self::Custom { id, name, .. } => ProviderProgram::Custom {
                id: id.clone(),
                name: name.clone(),
            },
        }
    }
}
