//! Forwards Claude account sessions between the shared controller and the Claude
//! session coordinator. The coordinator owns the launch sequence, its fences and
//! the quota semantics of runtime reports; this file only adapts the controller.
#![deny(clippy::wildcard_enum_match_arm)]
use crate::{
    HarnessAccountsError, HarnessAccountsRuntime, harness_accounts_composition::ClaudeCoordinator,
    harness_accounts_error::selection_refusal, harness_accounts_managed::ManagedHarness,
};
use acp_client_runtime::{ExternalProviderLaunch, LaunchEnvPolicy};
use claude_account_adapter::{
    ClaudeAdapterError, ClaudeEpochLivenessHandle, ClaudeLaunchSpec, ClaudeQuotaReport,
    ClaudeQuotaSink, ClaudeSessionPool, PreparedClaudeSession, RuntimeState, claude_model_limit_id,
    claude_owner_scope,
};
use switchboard_account_contracts::{
    AccountHarnessKind, AccountProfile, AccountProfileId, AccountProfileStorePort,
    AccountRouterHookPort, DoorEpoch, PersonId, ProfileQuotaHealth, QuotaUpdateKind,
    SessionPinStorePort,
};
use switchboard_account_controller::{AccountAdapterRegistry, PoolRequest, ReservationGuard};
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

impl ManagedHarness for ClaudeCoordinator {
    const KIND: AccountHarnessKind = AccountHarnessKind::Claude;
    fn model_limit(model: Option<&str>) -> Option<&'static str> {
        model.and_then(claude_model_limit_id)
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

/// A Claude worker's usage reports, sent to the controller on the owner's behalf.
struct UsageSink<'a, R, H> {
    runtime: &'a HarnessAccountsRuntime<R, H>,
    owner: &'a PersonId,
}
impl<R: AccountAdapterRegistry, H: AccountRouterHookPort> ClaudeQuotaSink for UsageSink<'_, R, H> {
    type Error = HarnessAccountsError;
    fn machine_id(&self) -> &workspace_ids::MachineId {
        &self.runtime.pins.machine
    }
    async fn load_profile(
        &self,
        id: AccountProfileId,
    ) -> Result<Option<AccountProfile>, HarnessAccountsError> {
        Ok(self.runtime.controller().store().load_profile(id).await?)
    }
    async fn observe(&self, report: ClaudeQuotaReport<'_>) -> Result<(), HarnessAccountsError> {
        let request = PoolRequest {
            scope: &report.scope,
            requester: self.owner,
            limit_id: report.limit_id,
            active_sessions: report.affected_sessions,
        };
        self.runtime
            .controller()
            .observe_quota(
                &request,
                report.profile_id,
                report.health,
                report.kind,
                report.is_load_bearing,
            )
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
        self.claude.confirm_startup_launch(spec)?;
        self.controller().door_ready(spec.profile_id, spec.epoch);
        Ok(())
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
        let live = self.claude.confirm_launch(session, spec)?;
        self.controller().door_ready(spec.profile_id, spec.epoch);
        Ok(live)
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

    /// The worker `id` needs when none is running for it.
    pub async fn prepare_claude_worker_launch(
        &self,
        owner: &PersonId,
        id: AccountProfileId,
    ) -> Result<ClaudeLaunchSpec, HarnessAccountsError> {
        let request = PoolRequest {
            scope: &claude_owner_scope(self.pins.machine.clone(), owner),
            requester: owner,
            limit_id: None,
            active_sessions: &[],
        };
        self.claude
            .prepare_worker_launch(&SessionPool::scoped(self, &request), id)
            .await
    }

    /// A usage report from `reporter`, a Claude session the owner's worker runs.
    /// It counts against the profile the session is pinned to; a session with no
    /// pin has no profile to report against.
    pub async fn observe_claude_usage_update(
        &self,
        owner: &PersonId,
        reporter: &SessionRef,
        usage_json: &str,
    ) -> Result<(), HarnessAccountsError> {
        let Some(id) = self.pins.pinned_profile(reporter).await? else {
            return Ok(());
        };
        self.claude
            .observe_usage_update(
                &UsageSink {
                    runtime: self,
                    owner,
                },
                id,
                reporter,
                usage_json,
            )
            .await
    }
}

/// Use the complete environment the adapter builds for this profile.
/// Arguments stay as configured so `prepare_claude_launch` still qualifies them.
pub fn apply_claude_launch_spec(
    launch: &mut ExternalProviderLaunch,
    spec: &ClaudeLaunchSpec,
) -> Result<(), ClaudeAdapterError> {
    let ambient = crate::harness_accounts_startup::harness_launch_ambient();
    launch.environment =
        spec.launch_environment(&launch.arguments, &launch.environment, &ambient)?;
    launch.env_policy = LaunchEnvPolicy::ClearAndAllowlist;
    Ok(())
}
