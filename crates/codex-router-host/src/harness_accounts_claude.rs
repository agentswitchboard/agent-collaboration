//! Wires Claude account sessions through the shared controller and the Claude door fence.
#![deny(clippy::wildcard_enum_match_arm)]
use crate::{
    HarnessAccountsError, HarnessAccountsRuntime, harness_accounts_composition::selection_refusal,
};
use acp_client_runtime::{ExternalProviderLaunch, LaunchEnvPolicy};
use claude_account_adapter::{ClaudeAdapterError, ClaudeLaunchSpec};
use switchboard_account_contracts::{
    AccountHarnessKind, AccountProfileId, AccountProfileStorePort, AccountRouterHookPort,
    DoorEpoch, LaunchMode, PersonId, ProfileHomeKind,
};
use switchboard_account_controller::{
    AccountAdapterRegistry, ControllerError, PoolRequest, ReservationGuard,
};
use workspace_ids::SessionRef;

type ClaudeLaunch = (AccountProfileId, ClaudeLaunchSpec, ReservationGuard);

impl<R: AccountAdapterRegistry, H: AccountRouterHookPort> HarnessAccountsRuntime<R, H> {
    pub async fn select_and_pin_claude_session(
        &self,
        request: &PoolRequest<'_>,
        session: &SessionRef,
        previous: Option<AccountProfileId>,
    ) -> Result<ClaudeLaunch, HarnessAccountsError> {
        if request.scope.harness != AccountHarnessKind::Claude {
            return Err(ControllerError::OutsideScope.into());
        }
        let (id, guard) = self
            .controller()
            .select_and_pin_new_session(request, session, previous, true)
            .await
            .map_err(|err| selection_refusal(request, err))?;
        let spec = self
            .claude_launch(request.requester, id, session, LaunchMode::Create)
            .await?;
        Ok((id, spec, guard))
    }

    /// Restore only onto the session's durable pin. An unusable pin is refused, never re-selected.
    pub async fn restore_pinned_claude_session(
        &self,
        request: &PoolRequest<'_>,
        session: &SessionRef,
    ) -> Result<ClaudeLaunch, HarnessAccountsError> {
        if request.scope.harness != AccountHarnessKind::Claude {
            return Err(ControllerError::OutsideScope.into());
        }
        let (id, guard) = self
            .controller()
            .acquire_pinned_session(request, session, true)
            .await?;
        let mode = LaunchMode::RestorePinned {
            session: session.clone(),
        };
        let spec = self
            .claude_launch(request.requester, id, session, mode)
            .await?;
        Ok((id, spec, guard))
    }

    async fn claude_launch(
        &self,
        requester: &PersonId,
        id: AccountProfileId,
        session: &SessionRef,
        mode: LaunchMode,
    ) -> Result<ClaudeLaunchSpec, HarnessAccountsError> {
        let profile = self
            .controller()
            .store()
            .load_profile(id)
            .await?
            .filter(|p| {
                p.harness == AccountHarnessKind::Claude
                    && p.home == ProfileHomeKind::ManagedIsolated
            })
            .ok_or(ControllerError::OutsideScope)?;
        let home = self.claude.prepare_door(&profile).await?;
        let mut lifecycle = self.claude_lifecycle.lock().await;
        let epoch = lifecycle.bind_probed_door(&home)?;
        let spec = self
            .claude
            .launch_spec_for_requester(&profile, requester, epoch, mode)
            .await?;
        Ok(lifecycle.bind_session_launch(session, id, spec)?)
    }

    pub async fn on_claude_door_crashed(
        &self,
        id: AccountProfileId,
        epoch: DoorEpoch,
    ) -> Result<(), ClaudeAdapterError> {
        self.claude_lifecycle
            .lock()
            .await
            .on_door_crashed(id, epoch)
    }

    pub async fn validate_claude_prompt_dispatch(
        &self,
        session: &SessionRef,
        id: AccountProfileId,
        epoch: DoorEpoch,
    ) -> Result<(), ClaudeAdapterError> {
        self.claude_lifecycle
            .lock()
            .await
            .validate_prompt_dispatch(session, id, epoch)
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
