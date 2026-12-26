//! Forwards Claude account sessions between the shared controller and the Claude
//! session coordinator. The coordinator owns the launch sequence, its fences and
//! the quota semantics of runtime reports; this file only adapts the controller.
#![deny(clippy::wildcard_enum_match_arm)]
use crate::{
    HarnessAccountsError, HarnessAccountsRuntime, harness_accounts_composition::ClaudeCoordinator,
    harness_accounts_managed::ManagedHarness,
};
use acp_client_runtime::{ExternalProviderLaunch, LaunchEnvPolicy};
use claude_account_adapter::{
    ClaudeAdapterError, ClaudeLaunchSpec, ClaudeQuotaReport, ClaudeQuotaSink, RuntimeState,
    claude_model_limit_id,
};
use switchboard_account_contracts::{
    AccountHarnessKind, AccountProfile, AccountProfileId, AccountProfileStorePort,
    AccountRouterHookPort, DoorEpoch, PersonId, SessionPinStorePort,
};
use switchboard_account_controller::{AccountAdapterRegistry, PoolRequest};
use workspace_ids::SessionRef;

impl ManagedHarness for ClaudeCoordinator {
    const KIND: AccountHarnessKind = AccountHarnessKind::Claude;
    fn model_limit(model: Option<&str>) -> Option<&'static str> {
        model.and_then(claude_model_limit_id)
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

impl<R: AccountAdapterRegistry, H: AccountRouterHookPort> HarnessAccountsRuntime<R, H> {
    /// The program is ready: its account's door serves from now on.
    pub fn confirm_claude_worker_ready(
        &self,
        spec: &ClaudeLaunchSpec,
    ) -> Result<(), ClaudeAdapterError> {
        self.claude.confirm_worker_ready(spec)?;
        self.controller().door_ready(spec.profile_id, spec.epoch);
        Ok(())
    }

    /// The program did not start: its account's door pauses.
    pub fn record_claude_worker_start_failure(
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

    pub fn validate_claude_prompt_dispatch(
        &self,
        session: &SessionRef,
        id: AccountProfileId,
        epoch: DoorEpoch,
    ) -> Result<(), ClaudeAdapterError> {
        self.claude.validate_prompt_dispatch(session, id, epoch)
    }

    /// The worker `id` needs when none is running for it.
    pub async fn prepare_claude_worker_launch(
        &self,
        owner: &PersonId,
        id: AccountProfileId,
    ) -> Result<ClaudeLaunchSpec, HarnessAccountsError> {
        let profile = self
            .controller()
            .store()
            .load_profile(id)
            .await?
            .ok_or(ClaudeAdapterError::NoEligibleProfile)?;
        Ok(self.claude.prepare_worker_launch(&profile, owner).await?)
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
