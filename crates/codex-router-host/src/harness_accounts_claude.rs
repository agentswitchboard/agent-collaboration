//! Forwards Claude account sessions between the shared controller and the Claude
//! session coordinator. The coordinator owns the launch sequence and its fences.
#![deny(clippy::wildcard_enum_match_arm)]
use crate::{
    HarnessAccountsError, HarnessAccountsRuntime, harness_accounts_composition::selection_refusal,
};
use acp_client_runtime::{ExternalProviderLaunch, LaunchEnvPolicy};
use claude_account_adapter::{
    ClaudeAdapterError, ClaudeEpochLivenessHandle, ClaudeLaunchSpec, RuntimeState,
};
use switchboard_account_contracts::{
    AccountHarnessKind, AccountProfile, AccountProfileId, AccountProfileStorePort,
    AccountRouterHookPort, DoorEpoch, LaunchMode, PersonId, ProfileHomeKind, QuotaUpdateKind,
};
use switchboard_account_controller::{
    AccountAdapterRegistry, ControllerError, PoolRequest, ReservationGuard,
};
use workspace_ids::SessionRef;

/// A pinned profile and its prepared, not yet confirmed, launch specification.
type ClaudeLaunch = (AccountProfileId, ClaudeLaunchSpec, ReservationGuard);

impl<R: AccountAdapterRegistry, H: AccountRouterHookPort> HarnessAccountsRuntime<R, H> {
    async fn claude_scope(
        &self,
        request: &PoolRequest<'_>,
        session: &SessionRef,
    ) -> Result<(), HarnessAccountsError> {
        if request.scope.harness != AccountHarnessKind::Claude {
            return Err(ControllerError::OutsideScope.into());
        }
        Ok(self
            .pins
            .require_session_harness(session, AccountHarnessKind::Claude)
            .await?)
    }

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

    /// The boot worker initialized: its door becomes ready.
    pub fn confirm_claude_startup_door_ready(
        &self,
        spec: &ClaudeLaunchSpec,
    ) -> Result<(), ClaudeAdapterError> {
        self.claude.confirm_startup_launch(spec)
    }

    /// The boot worker failed to start: its door backs off.
    pub fn fail_claude_door_start(
        &self,
        id: AccountProfileId,
        epoch: DoorEpoch,
    ) -> Result<(), ClaudeAdapterError> {
        self.claude.on_door_crashed(id, epoch)
    }

    /// The current lifecycle state of one Claude profile's door, if it has one.
    pub fn claude_door_state(
        &self,
        id: AccountProfileId,
    ) -> Result<Option<RuntimeState>, ClaudeAdapterError> {
        self.claude.door_state(id)
    }

    async fn claude_profile(
        &self,
        id: AccountProfileId,
    ) -> Result<AccountProfile, HarnessAccountsError> {
        Ok(self
            .controller()
            .store()
            .load_profile(id)
            .await?
            .filter(|p| {
                p.harness == AccountHarnessKind::Claude
                    && p.home == ProfileHomeKind::ManagedIsolated
            })
            .ok_or(ControllerError::OutsideScope)?)
    }

    /// Pin a new Claude session and prepare its launch. The session dispatches
    /// only after `confirm_claude_launch`.
    pub async fn select_and_pin_claude_session(
        &self,
        request: &PoolRequest<'_>,
        session: &SessionRef,
        previous: Option<AccountProfileId>,
    ) -> Result<ClaudeLaunch, HarnessAccountsError> {
        self.claude_scope(request, session).await?;
        let (id, guard) = self
            .controller()
            .select_and_pin_new_session(request, session, previous, true)
            .await
            .map_err(|err| selection_refusal(request, err))?;
        let profile = self.claude_profile(id).await?;
        let spec = self
            .claude
            .prepare_launch(&profile, request.requester, session, LaunchMode::Create)
            .await?;
        Ok((id, spec, guard))
    }

    /// Restore only onto the session's durable pin. An unusable pin is refused, never re-selected.
    pub async fn restore_pinned_claude_session(
        &self,
        request: &PoolRequest<'_>,
        session: &SessionRef,
    ) -> Result<ClaudeLaunch, HarnessAccountsError> {
        self.claude_scope(request, session).await?;
        let (id, guard) = self
            .controller()
            .acquire_pinned_session(request, session, true)
            .await?;
        let profile = self.claude_profile(id).await?;
        let mode = LaunchMode::RestorePinned {
            session: session.clone(),
        };
        let spec = self
            .claude
            .prepare_launch(&profile, request.requester, session, mode)
            .await?;
        Ok((id, spec, guard))
    }

    /// The worker started and holds the session: from now on it may dispatch.
    pub fn confirm_claude_launch(
        &self,
        session: &SessionRef,
        spec: &ClaudeLaunchSpec,
    ) -> Result<ClaudeEpochLivenessHandle, ClaudeAdapterError> {
        self.claude.confirm_launch(session, spec)
    }

    /// The worker or the session inside it failed to start.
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

    /// Feed one runtime rate-limit status (the `_claude/rateLimit` payload) for a
    /// profile into its health. A rejection blocks the profile at once, so the next
    /// selection fails over; an allowed status never clears a block by itself.
    /// The controller's refresh request is not acted on: the Claude CLI has no
    /// authoritative usage read to confirm a recovery with.
    pub async fn record_claude_rate_limit_response(
        &self,
        request: &PoolRequest<'_>,
        id: AccountProfileId,
        payload: &[u8],
    ) -> Result<(), HarnessAccountsError> {
        let health = self.claude.runtime_rate_limit_health(payload)?;
        self.controller()
            .observe_quota(
                request,
                id,
                health,
                QuotaUpdateKind::SparseIncremental,
                true,
            )
            .await?;
        Ok(())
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
