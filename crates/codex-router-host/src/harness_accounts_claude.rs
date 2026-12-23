//! Forwards Claude account sessions between the shared controller and the Claude
//! session coordinator. The coordinator owns the launch sequence, its fences and
//! the quota semantics of runtime reports; this file only adapts the controller.
#![deny(clippy::wildcard_enum_match_arm)]
use crate::{
    HarnessAccountsError, HarnessAccountsRuntime, harness_accounts_composition::selection_refusal,
};
use acp_client_runtime::{ExternalProviderLaunch, LaunchEnvPolicy};
use claude_account_adapter::{
    ClaudeAdapterError, ClaudeEpochLivenessHandle, ClaudeLaunchSpec, ClaudeSessionPool,
    PreparedClaudeSession, RuntimeState,
};
use switchboard_account_contracts::{
    AccountHarnessKind, AccountProfile, AccountProfileId, AccountProfileStorePort,
    AccountRouterHookPort, DoorEpoch, ExhaustionScope, PersonId, ProfileQuotaHealth,
    QuotaUpdateKind,
};
use switchboard_account_controller::{
    AccountAdapterRegistry, ControllerError, PoolRequest, ReservationGuard,
};
use workspace_ids::SessionRef;

type ClaudeLaunch = PreparedClaudeSession<ReservationGuard>;

/// The controller, scoped to one request, as the Claude coordinator sees it.
struct SessionPool<'a, R, H> {
    runtime: &'a HarnessAccountsRuntime<R, H>,
    request: &'a PoolRequest<'a>,
}
impl<R: AccountAdapterRegistry, H: AccountRouterHookPort> ClaudeSessionPool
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
    ) -> Result<(AccountProfileId, ReservationGuard), HarnessAccountsError> {
        self.runtime
            .controller()
            .select_and_pin_new_session(self.request, session, previous, true)
            .await
            .map_err(|err| selection_refusal(self.request, err))
    }
    async fn acquire_pin(
        &self,
        session: &SessionRef,
    ) -> Result<(AccountProfileId, ReservationGuard), HarnessAccountsError> {
        Ok(self
            .runtime
            .controller()
            .acquire_pinned_session(self.request, session, true)
            .await?)
    }
    async fn load_profile(
        &self,
        id: AccountProfileId,
    ) -> Result<Option<AccountProfile>, HarnessAccountsError> {
        Ok(self.runtime.controller().store().load_profile(id).await?)
    }
    async fn observe_quota(
        &self,
        id: AccountProfileId,
        health: ProfileQuotaHealth,
        kind: QuotaUpdateKind,
        is_load_bearing: bool,
    ) -> Result<(), HarnessAccountsError> {
        self.runtime
            .controller()
            .observe_quota(self.request, id, health, kind, is_load_bearing)
            .await?;
        Ok(())
    }
}

impl<'a, R, H> SessionPool<'a, R, H> {
    // A free constructor, not a runtime method: a method on the runtime that
    // named this module's type would tie the two modules into a cycle.
    fn scoped(runtime: &'a HarnessAccountsRuntime<R, H>, request: &'a PoolRequest<'a>) -> Self {
        Self { runtime, request }
    }
}

impl<R: AccountAdapterRegistry, H: AccountRouterHookPort> HarnessAccountsRuntime<R, H> {
    /// The specification the Host's boot Claude worker runs under: one of the
    /// owner's Claude profiles, its door left Starting. No session pin is written.
    pub async fn prepare_claude_startup_launch(
        &self,
        owner: &PersonId,
    ) -> Result<ClaudeLaunchSpec, HarnessAccountsError> {
        let profiles = self
            .controller()
            .store()
            .list_profiles(AccountHarnessKind::Claude)
            .await?;
        Ok(self.claude.prepare_startup_launch(&profiles, owner).await?)
    }

    pub fn confirm_claude_startup_door_ready(
        &self,
        spec: &ClaudeLaunchSpec,
    ) -> Result<(), ClaudeAdapterError> {
        self.claude.confirm_startup_launch(spec)
    }

    pub fn fail_claude_door_start(
        &self,
        id: AccountProfileId,
        epoch: DoorEpoch,
    ) -> Result<(), ClaudeAdapterError> {
        self.claude.on_door_crashed(id, epoch)
    }

    pub fn claude_door_state(
        &self,
        id: AccountProfileId,
    ) -> Result<Option<RuntimeState>, ClaudeAdapterError> {
        self.claude.door_state(id)
    }

    pub async fn select_and_pin_claude_session(
        &self,
        request: &PoolRequest<'_>,
        session: &SessionRef,
        previous: Option<AccountProfileId>,
    ) -> Result<ClaudeLaunch, HarnessAccountsError> {
        self.claude
            .select_and_pin(&SessionPool::scoped(self, request), session, previous)
            .await
    }

    pub async fn restore_pinned_claude_session(
        &self,
        request: &PoolRequest<'_>,
        session: &SessionRef,
    ) -> Result<ClaudeLaunch, HarnessAccountsError> {
        self.claude
            .restore_pinned(&SessionPool::scoped(self, request), session)
            .await
    }

    pub fn confirm_claude_launch(
        &self,
        session: &SessionRef,
        spec: &ClaudeLaunchSpec,
    ) -> Result<ClaudeEpochLivenessHandle, ClaudeAdapterError> {
        self.claude.confirm_launch(session, spec)
    }

    pub fn fail_claude_launch(
        &self,
        session: &SessionRef,
        spec: &ClaudeLaunchSpec,
    ) -> Result<(), ClaudeAdapterError> {
        self.claude.fail_launch(session, spec)
    }

    pub fn on_claude_door_crashed(
        &self,
        id: AccountProfileId,
        epoch: DoorEpoch,
    ) -> Result<(), ClaudeAdapterError> {
        self.claude.on_door_crashed(id, epoch)
    }

    pub fn validate_claude_prompt_dispatch(
        &self,
        session: &SessionRef,
        id: AccountProfileId,
        epoch: DoorEpoch,
    ) -> Result<(), ClaudeAdapterError> {
        self.claude.validate_prompt_dispatch(session, id, epoch)
    }

    pub async fn record_claude_rate_limit_response(
        &self,
        request: &PoolRequest<'_>,
        id: AccountProfileId,
        payload: &[u8],
    ) -> Result<(), HarnessAccountsError> {
        self.claude
            .record_rate_limit_response(&SessionPool::scoped(self, request), id, payload)
            .await
    }

    /// A usage report from the boot Claude worker, which runs under profile `id`
    /// on the owner's behalf: the request is the owner's, scoped to that profile.
    pub async fn observe_claude_usage_update(
        &self,
        owner: &PersonId,
        id: AccountProfileId,
        usage_json: &str,
    ) -> Result<(), HarnessAccountsError> {
        let profile = self
            .controller()
            .store()
            .load_profile(id)
            .await?
            .ok_or(ControllerError::OutsideScope)?;
        let scope = ExhaustionScope {
            harness: AccountHarnessKind::Claude,
            machine_id: self.pins.machine.clone(),
            eligibility: profile.credential,
        };
        let request = PoolRequest {
            scope: &scope,
            requester: owner,
            limit_id: None,
            active_sessions: &[],
        };
        self.claude
            .observe_usage_update(&SessionPool::scoped(self, &request), id, usage_json)
            .await
    }
}

/// Copy a profile's launch specification onto a Claude provider launch: a cleared,
/// allowlisted environment built by the adapter from this process's environment.
/// Arguments stay as configured so `prepare_claude_launch` still qualifies them.
pub fn apply_claude_launch_spec(
    launch: &mut ExternalProviderLaunch,
    spec: &ClaudeLaunchSpec,
) -> Result<(), ClaudeAdapterError> {
    let ambient = crate::harness_accounts_composition::claude_launch_ambient();
    launch.environment =
        spec.launch_environment(&launch.arguments, &launch.environment, &ambient)?;
    launch.env_policy = LaunchEnvPolicy::ClearAndAllowlist;
    Ok(())
}
