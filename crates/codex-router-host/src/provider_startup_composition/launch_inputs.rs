//! Switchboard provider configuration and managed executable resolution.
use crate::ExternalProviderLaunchBinding;
use collaboration_protocol::{NonEmptyText, ProviderKind};
use std::{
    ffi::OsStr,
    io,
    path::{Path, PathBuf},
};
#[derive(Clone, Debug, Eq, PartialEq)]
#[cfg_attr(
    any(test, feature = "test-support"),
    expect(
        clippy::large_enum_variant,
        reason = "One launch descriptor per configured provider exists only during startup; fixture_principal pushes Launch over the variant threshold under test/test-support"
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

pub(super) fn resolve_account_executable(
    executable: &Path,
    search_path: Option<&OsStr>,
    home: Option<&Path>,
) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    if executable.is_absolute() {
        return Some(executable.to_owned());
    }
    let mut directories = search_path
        .into_iter()
        .flat_map(std::env::split_paths)
        .filter(|dir| dir.is_absolute())
        .collect::<Vec<_>>();
    if let Some(local) = home
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(".local/bin"))
        && !directories.contains(&local)
    {
        directories.push(local);
    }
    directories
        .into_iter()
        .map(|dir| dir.join(executable))
        .find(|path| {
            path.metadata()
                .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
        })
}

/// CLI probes may need an absolute path. Resolving one must never rewrite
/// the configured Cursor ACP launch or decide whether the endpoint can start.
pub(crate) fn resolve_account_cli_paths(
    providers: &mut [ExternalProviderStartup],
) -> io::Result<crate::HarnessCliPaths> {
    let mut cli = crate::HarnessCliPaths::default();
    for provider in providers {
        let ExternalProviderStartup::Launch(binding) = provider else {
            continue;
        };
        match binding.provider {
            ProviderKind::ClaudeCode => {
                cli.claude = crate::global_claude_executable::resolve_bound_claude_executable(
                    &binding.launch.environment,
                );
            }
            ProviderKind::Cursor => {
                let path = binding
                    .launch
                    .environment
                    .iter()
                    .rev()
                    .find(|(key, _)| key == "PATH")
                    .map(|(_, value)| std::ffi::OsString::from(value))
                    .or_else(|| std::env::var_os("PATH"));
                cli.cursor = resolve_account_executable(
                    &binding.launch.executable,
                    path.as_deref(),
                    std::env::home_dir().as_deref(),
                );
            }
            ProviderKind::Antigravity => {}
        }
    }
    Ok(cli)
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
