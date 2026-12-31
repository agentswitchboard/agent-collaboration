//! Provider-owned destination disclosed before a persistent permission choice.

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ProviderPersistenceTarget {
    Disclosed(&'static str),
    #[default]
    Unspecified,
}

impl ProviderPersistenceTarget {
    pub const fn disclosure(self) -> &'static str {
        match self {
            Self::Disclosed(destination) => destination,
            Self::Unspecified => "the agent's own persistent permissions (location not reported)",
        }
    }
}
