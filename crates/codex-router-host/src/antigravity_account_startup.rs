//! Wire the same executable into probe and ACP startup. The retirement task owns
//! the confirmed epoch until the worker exits or the Host tears the task down.
use crate::{
    ExternalProviderLaunch, HarnessAccountsRuntime,
    harness_accounts_antigravity::apply_antigravity_launch_spec,
};
use antigravity_account_adapter::{AntigravityAdapterError, AntigravityLaunchSpec};
use std::{
    env,
    ffi::OsStr,
    path::{Path, PathBuf},
    sync::Arc,
};
use switchboard_account_contracts::{AccountProfileId, DoorEpoch, PersonId};

fn executable_file(path: &Path) -> bool {
    path.is_absolute()
        && path.is_file()
        && rustix::fs::accessat(
            rustix::fs::CWD,
            path,
            rustix::fs::Access::EXEC_OK,
            rustix::fs::AtFlags::EACCESS,
        )
        .is_ok()
}

fn resolve_executable(launch: &ExternalProviderLaunch) -> Option<PathBuf> {
    let name = &launch.executable;
    if name.is_absolute() {
        return executable_file(name).then(|| name.clone());
    }
    let configured = launch
        .environment
        .iter()
        .rev()
        .find(|(key, _)| key == "PATH")
        .map(|(_, v)| OsStr::new(v));
    let inherited = env::var_os("PATH");
    let local = if configured.is_none() {
        env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/bin"))
    } else {
        None
    };
    configured
        .or(inherited.as_deref())
        .into_iter()
        .flat_map(env::split_paths)
        .chain(local)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(name))
        .find(|path| executable_file(path))
}

pub(super) struct PendingAntigravityDoor {
    accounts: Arc<HarnessAccountsRuntime>,
    spec: Option<AntigravityLaunchSpec>,
}
impl PendingAntigravityDoor {
    pub(super) async fn prepare(
        accounts: Arc<HarnessAccountsRuntime>,
        owner: Option<&PersonId>,
        launch: &mut ExternalProviderLaunch,
    ) -> Result<(Self, acp_provider_adapters::AntigravityAcpBehavior), &'static str> {
        let owner = owner.ok_or("No enrolled account owner for Antigravity")?;
        launch.executable =
            resolve_executable(launch).ok_or("Antigravity executable unavailable")?;
        let spec = accounts
            .prepare_antigravity_startup_door(owner, launch.executable.clone())
            .await
            .map_err(|_| "No usable managed Antigravity profile")?;
        let door = Self {
            accounts,
            spec: Some(spec),
        };
        let spec = door.spec.as_ref().ok_or("Missing Antigravity launch")?;
        apply_antigravity_launch_spec(launch, spec)
            .map_err(|_| "Invalid managed Antigravity launch")?;
        let behavior = spec.acp_api_key().map_or_else(
            acp_provider_adapters::AntigravityAcpBehavior::default,
            acp_provider_adapters::AntigravityAcpBehavior::with_api_key,
        );
        Ok((door, behavior))
    }

    pub(super) fn confirm(mut self) -> Result<RetiringAntigravityDoor, AntigravityAdapterError> {
        let spec = self
            .spec
            .as_ref()
            .ok_or(AntigravityAdapterError::DoorUnavailable)?;
        self.accounts.confirm_antigravity_startup_door_ready(spec)?;
        let ready = RetiringAntigravityDoor {
            accounts: self.accounts.clone(),
            profile: spec.profile_id,
            epoch: spec.epoch,
        };
        self.spec = None;
        Ok(ready)
    }
}

impl Drop for PendingAntigravityDoor {
    fn drop(&mut self) {
        if let Some(spec) = &self.spec
            && let Err(error) = self
                .accounts
                .fail_antigravity_door_start(spec.profile_id, spec.epoch)
        {
            tracing::warn!(%error,"could not record failed Antigravity worker startup");
        }
    }
}

pub(super) struct RetiringAntigravityDoor {
    accounts: Arc<HarnessAccountsRuntime>,
    profile: AccountProfileId,
    epoch: DoorEpoch,
}
impl RetiringAntigravityDoor {
    pub(super) fn bind_login(
        &self,
        binding: &mut crate::external_provider_supervisor::ExternalProviderBinding,
    ) {
        binding.bind_account_login(&self.accounts, self.profile, self.epoch);
    }
}

impl Drop for RetiringAntigravityDoor {
    fn drop(&mut self) {
        if let Err(error) = self
            .accounts
            .on_antigravity_door_crashed(self.profile, self.epoch)
        {
            tracing::warn!(%error,"could not retire Antigravity worker epoch");
        }
    }
}

#[cfg(test)]
#[path = "antigravity_account_startup_test.rs"]
mod tests;
