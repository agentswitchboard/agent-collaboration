//! Connect the shared controller to the Antigravity coordinator and ACP launch.
use crate::{
    HarnessAccountsError, HarnessAccountsRuntime,
    harness_accounts_antigravity_compose::AntigravityCoordinator,
    harness_accounts_error::selection_refusal, harness_accounts_managed::ManagedHarness,
    harness_accounts_startup::harness_launch_ambient,
};
use acp_client_runtime::{ExternalProviderLaunch, LaunchEnvPolicy};
use antigravity_account_adapter::{
    AntigravityAdapterError, AntigravityEpochLivenessHandle, AntigravityLaunchSpec,
    AntigravitySessionPool, RuntimeState,
};
use switchboard_account_contracts::{
    AccountHarnessKind, AccountProfile, AccountProfileId, AccountProfileStorePort,
    AccountRouterHookPort, DoorEpoch, PersonId,
};
use switchboard_account_controller::{AccountAdapterRegistry, PoolRequest, ReservationGuard};
use workspace_ids::SessionRef;

type AntigravityLaunch = (AccountProfileId, AntigravityLaunchSpec, ReservationGuard);

struct SessionPool<'a, R, H> {
    runtime: &'a HarnessAccountsRuntime<R, H>,
    request: &'a PoolRequest<'a>,
}
impl<'a, R, H> SessionPool<'a, R, H> {
    fn scoped(runtime: &'a HarnessAccountsRuntime<R, H>, request: &'a PoolRequest<'a>) -> Self {
        Self { runtime, request }
    }
}
impl<R: AccountAdapterRegistry, H: AccountRouterHookPort> AntigravitySessionPool
    for SessionPool<'_, R, H>
{
    type Guard = ReservationGuard;
    type Error = HarnessAccountsError;
    fn harness(&self) -> AccountHarnessKind {
        self.request.scope.harness
    }
    fn requester(&self) -> &PersonId {
        self.request.requester
    }
    async fn select_new(
        &self,
        session: &SessionRef,
        previous: Option<AccountProfileId>,
    ) -> Result<(AccountProfileId, Self::Guard), Self::Error> {
        self.runtime
            .controller()
            .select_and_pin_new_session(self.request, session, previous, true)
            .await
            .map_err(|err| selection_refusal(self.request, err))
    }
    async fn acquire_pin(
        &self,
        session: &SessionRef,
    ) -> Result<(AccountProfileId, Self::Guard), Self::Error> {
        Ok(self
            .runtime
            .controller()
            .acquire_pinned_session(self.request, session, true)
            .await?)
    }
    async fn load_profile(
        &self,
        id: AccountProfileId,
    ) -> Result<Option<AccountProfile>, Self::Error> {
        Ok(self.runtime.controller().store().load_profile(id).await?)
    }
}

impl ManagedHarness for AntigravityCoordinator {
    const KIND: AccountHarnessKind = AccountHarnessKind::Antigravity;
    /// Antigravity reports one weekly limit per model group, not one per model.
    fn model_limit(_: Option<&str>) -> Option<&'static str> {
        None
    }
    fn active_sessions(&self) -> Result<Vec<SessionRef>, HarnessAccountsError> {
        Ok(self.active_sessions()?)
    }
    fn attach_created(
        &self,
        session: &SessionRef,
        id: AccountProfileId,
        epoch: DoorEpoch,
    ) -> Result<(), HarnessAccountsError> {
        Ok(self.attach_created_session(session, id, epoch)?)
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
    pub async fn select_and_pin_antigravity_session(
        &self,
        request: &PoolRequest<'_>,
        session: &SessionRef,
        previous: Option<AccountProfileId>,
    ) -> Result<AntigravityLaunch, HarnessAccountsError> {
        self.antigravity
            .select_and_pin(&SessionPool::scoped(self, request), session, previous)
            .await
    }

    pub async fn restore_pinned_antigravity_session(
        &self,
        request: &PoolRequest<'_>,
        session: &SessionRef,
    ) -> Result<AntigravityLaunch, HarnessAccountsError> {
        self.antigravity
            .restore_pinned(&SessionPool::scoped(self, request), session)
            .await
    }

    pub fn confirm_antigravity_launch(
        &self,
        session: &SessionRef,
        spec: &AntigravityLaunchSpec,
    ) -> Result<AntigravityEpochLivenessHandle, AntigravityAdapterError> {
        let live = self.antigravity.confirm_launch(session, spec)?;
        self.controller().door_ready(spec.profile_id, spec.epoch);
        Ok(live)
    }
    pub fn fail_antigravity_launch(
        &self,
        session: &SessionRef,
        spec: &AntigravityLaunchSpec,
    ) -> Result<(), AntigravityAdapterError> {
        self.antigravity.fail_launch(session, spec)
    }

    pub(crate) async fn prepare_antigravity_startup_door(
        &self,
        owner: &PersonId,
        executable: std::path::PathBuf,
    ) -> Result<AntigravityLaunchSpec, HarnessAccountsError> {
        self.antigravity
            .adapter()
            .bind_provider_executable(executable)?;
        let profiles = self
            .controller()
            .store()
            .list_profiles(AccountHarnessKind::Antigravity)
            .await?;
        Ok(self
            .antigravity
            .prepare_startup_door(&profiles, owner)
            .await?)
    }

    pub(crate) fn confirm_antigravity_startup_door_ready(
        &self,
        spec: &AntigravityLaunchSpec,
    ) -> Result<(), AntigravityAdapterError> {
        self.antigravity.confirm_startup_door_ready(spec)?;
        self.controller().door_ready(spec.profile_id, spec.epoch);
        Ok(())
    }

    pub(crate) fn fail_antigravity_door_start(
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
    pub fn on_antigravity_door_crashed(
        &self,
        id: AccountProfileId,
        epoch: DoorEpoch,
    ) -> Result<(), AntigravityAdapterError> {
        self.antigravity.on_door_crashed(id, epoch)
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
