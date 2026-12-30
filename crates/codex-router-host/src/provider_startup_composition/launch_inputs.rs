//! Switchboard provider launch settings.
use crate::ExternalProviderLaunchBinding;
use collaboration_protocol::{NonEmptyText, ProviderKind};
#[derive(Clone, Debug, Eq, PartialEq)]
#[cfg_attr(
    any(test, feature = "test-support", feature = "runtime-test-support"),
    expect(
        clippy::large_enum_variant,
        reason = "One launch descriptor per configured provider exists only during startup; fixture_principal pushes Launch over the variant threshold in fixture builds"
    )
)]
pub enum ExternalProviderStartup {
    Launch(ExternalProviderLaunchBinding),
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
            Self::Launch(binding) => Self::Launch(binding.with_work_roots(work_roots.to_vec())),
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
