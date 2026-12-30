//! Switchboard provider configuration and managed executable resolution.
use super::endpoint_description::text;
use crate::{ExternalProviderLaunchBinding, built_in_provider_profile::built_in_provider_profile};
use collaboration_protocol::{NonEmptyText, ProviderKind};
use std::{
    ffi::OsStr,
    io,
    path::{Path, PathBuf},
};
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

/// Account sign-in probes run the executables the boot Claude and Cursor workers
/// bind. A managed Cursor binding first resolves its executable, or becomes
/// unavailable when it cannot.
pub(crate) fn resolve_account_cli_paths(
    providers: &mut [ExternalProviderStartup],
) -> io::Result<crate::HarnessCliPaths> {
    let mut cli = crate::HarnessCliPaths::default();
    for provider in providers {
        provider.resolve_managed_cursor()?;
        let ExternalProviderStartup::Launch(binding) = provider else {
            continue;
        };
        match binding.provider {
            ProviderKind::ClaudeCode => {
                cli.claude = crate::global_claude_executable::resolve_bound_claude_executable(
                    &binding.launch.environment,
                );
            }
            ProviderKind::Cursor => cli.cursor = Some(binding.launch.executable.clone()),
            ProviderKind::Antigravity => {}
        }
    }
    Ok(cli)
}

impl ExternalProviderStartup {
    /// Resolve before the CLI probe clears its environment. The account registry
    /// and ACP launch then share the same absolute executable.
    pub(crate) fn resolve_managed_cursor(&mut self) -> io::Result<()> {
        let Self::Launch(binding) = self else {
            return Ok(());
        };
        if binding.provider != ProviderKind::Cursor || binding.launch.executable.is_absolute() {
            return Ok(());
        }
        let launch = &mut binding.launch;
        let path = launch
            .environment
            .iter()
            .rev()
            .find(|(key, _)| key == "PATH")
            .map(|(_, value)| std::ffi::OsString::from(value))
            .or_else(|| std::env::var_os("PATH"));
        match resolve_account_executable(
            &launch.executable,
            path.as_deref(),
            std::env::home_dir().as_deref(),
        ) {
            Some(executable) => launch.executable = executable,
            None => {
                *self = Self::Unavailable {
                    provider: ProviderKind::Cursor,
                    reason: text(&format!(
                        "Cursor executable '{}' was not found on PATH",
                        launch.executable.display()
                    ))?,
                    fix: text(built_in_provider_profile(ProviderKind::Cursor).install_fix)?,
                };
            }
        }
        Ok(())
    }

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
