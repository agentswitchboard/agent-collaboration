//! Connect the shared controller to the Antigravity coordinator and ACP launch.
use crate::{
    HarnessAccountsError, HarnessAccountsRuntime,
    harness_accounts_antigravity_compose::AntigravityCoordinator,
    harness_accounts_managed::ManagedHarness, harness_accounts_startup::harness_launch_ambient,
};
use acp_client_runtime::{ExternalProviderLaunch, LaunchEnvPolicy};
use antigravity_account_adapter::{AntigravityAdapterError, AntigravityLaunchSpec, RuntimeState};
use switchboard_account_contracts::{
    AccountHarnessKind, AccountProfileId, AccountProfileStorePort, AccountRouterHookPort,
    DoorEpoch, PersonId,
};
use switchboard_account_controller::AccountAdapterRegistry;
use workspace_ids::SessionRef;

impl ManagedHarness for AntigravityCoordinator {
    const KIND: AccountHarnessKind = AccountHarnessKind::Antigravity;
    /// Antigravity reports one weekly limit per model group, not one per model.
    fn model_limit(model: Option<&str>) -> Option<&'static str> {
        Some(match model {
            None | Some("" | "default" | "gemini") => "Gemini",
            Some(name) if name.starts_with("gemini-") => "Gemini",
            Some(_) => "third-party",
        })
    }
    fn active_sessions(&self) -> Result<Vec<SessionRef>, HarnessAccountsError> {
        Ok(self.active_sessions()?)
    }
    fn check_live(
        &self,
        session: &SessionRef,
        id: AccountProfileId,
        epoch: DoorEpoch,
    ) -> Result<(), HarnessAccountsError> {
        Ok(self.validate_prompt_dispatch(session, id, epoch)?)
    }
    fn crash_pause_ends_at_ms(
        &self,
        id: AccountProfileId,
    ) -> Result<Option<i64>, HarnessAccountsError> {
        Ok(self.door_availability(id)?.cooldown_until_ms)
    }
}

impl<R: AccountAdapterRegistry, H: AccountRouterHookPort> HarnessAccountsRuntime<R, H> {
    /// The worker `id` needs when none is running for it.
    pub(crate) async fn prepare_antigravity_worker_launch(
        &self,
        owner: &PersonId,
        id: AccountProfileId,
    ) -> Result<AntigravityLaunchSpec, HarnessAccountsError> {
        let profile = self
            .controller()
            .store()
            .load_profile(id)
            .await?
            .ok_or(AntigravityAdapterError::NoEligibleProfile)?;
        Ok(self
            .antigravity
            .prepare_worker_launch(&profile, owner)
            .await?)
    }

    pub(crate) fn confirm_antigravity_worker_ready(
        &self,
        spec: &AntigravityLaunchSpec,
    ) -> Result<(), AntigravityAdapterError> {
        self.antigravity.confirm_worker_ready(spec)?;
        self.controller().door_ready(spec.profile_id, spec.epoch);
        Ok(())
    }

    pub(crate) fn record_antigravity_worker_start_failure(
        &self,
        id: AccountProfileId,
        epoch: DoorEpoch,
    ) -> Result<(), AntigravityAdapterError> {
        self.antigravity.fail_door_start(id, epoch)
    }
    pub fn antigravity_door_state(
        &self,
        id: AccountProfileId,
    ) -> Result<Option<RuntimeState>, AntigravityAdapterError> {
        self.antigravity.door_state(id)
    }
    pub fn validate_antigravity_prompt_dispatch(
        &self,
        session: &SessionRef,
        id: AccountProfileId,
        epoch: DoorEpoch,
    ) -> Result<(), AntigravityAdapterError> {
        self.antigravity
            .validate_prompt_dispatch(session, id, epoch)
    }
}

/// Apply the adapter's complete arguments and environment only after validation.
pub(crate) fn apply_antigravity_launch_spec(
    launch: &mut ExternalProviderLaunch,
    spec: &AntigravityLaunchSpec,
) -> Result<(), AntigravityAdapterError> {
    let ambient = harness_launch_ambient();
    let environment = spec.launch_environment(&launch.environment, &ambient)?;
    launch.environment = environment;
    launch.arguments.clone_from(&spec.arguments);
    launch.env_policy = LaunchEnvPolicy::ClearAndAllowlist;
    Ok(())
}
