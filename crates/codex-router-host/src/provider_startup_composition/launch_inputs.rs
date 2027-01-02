//! Switchboard provider launch settings.
use crate::ExternalProviderLaunchBinding;
use collaboration_protocol::{NonEmptyText, ProviderKind};
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ExternalProviderStartup {
    Launch(Box<ExternalProviderLaunchBinding>),
    Unavailable {
        provider: ProviderKind,
        reason: NonEmptyText,
        fix: NonEmptyText,
    },
}

impl ExternalProviderStartup {
    /// A launch that starts its auto sessions with these work roots (D1 R18);
    /// an unavailable provider is unchanged.
    #[must_use]
    pub fn with_work_roots(self, work_roots: &[std::path::PathBuf]) -> Self {
        match self {
            Self::Launch(mut binding) => {
                binding.work_roots = work_roots.to_vec();
                Self::Launch(binding)
            }
            unavailable @ Self::Unavailable { .. } => unavailable,
        }
    }

    /// The person's own settings, which a session of this launch finds beside the Router's.
    #[must_use]
    pub(crate) fn with_personal_settings(
        mut self,
        settings: Option<&switchboard_harness_setup::PersonalSettings>,
    ) -> Self {
        if let Self::Launch(binding) = &mut self {
            binding.personal_settings = settings.cloned().map(std::sync::Arc::new);
        }
        self
    }

    pub fn unavailable(
        provider: ProviderKind,
        reason: String,
        fix: String,
    ) -> Result<Self, &'static str> {
        Ok(Self::Unavailable {
            provider,
            reason: NonEmptyText::try_from(reason)?,
            fix: NonEmptyText::try_from(fix)?,
        })
    }
}
