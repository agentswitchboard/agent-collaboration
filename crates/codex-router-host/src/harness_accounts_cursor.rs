use crate::{HarnessAccountsError as Error, HarnessAccountsRuntime};
use cursor_account_adapter::{CursorLaunchSpec, parse_cursor_rate_limit_error};
use switchboard_account_contracts::{
    AccountHarnessKind, AccountProfileId, AccountProfileStorePort, AccountRouterHookPort,
    DoorEpoch, LaunchMode, QuotaUpdateKind,
};
use switchboard_account_controller::{
    AccountAdapterRegistry, ControllerError, PoolRequest, ReservationGuard,
};
use workspace_ids::SessionRef;

type Launch = (AccountProfileId, CursorLaunchSpec, ReservationGuard);
fn check_scope(request: &PoolRequest<'_>) -> Result<(), Error> {
    if request.scope.harness != AccountHarnessKind::Cursor {
        return Err(ControllerError::OutsideScope.into());
    }
    Ok(())
}
impl<R: AccountAdapterRegistry, H: AccountRouterHookPort> HarnessAccountsRuntime<R, H> {
    pub async fn select_and_pin_cursor_session(
        &self,
        request: &PoolRequest<'_>,
        session: &SessionRef,
        previous: Option<AccountProfileId>,
    ) -> Result<Launch, Error> {
        check_scope(request)?;
        let (id, guard) = self
            .controller()
            .select_and_pin_new_session(request, session, previous, true)
            .await?;
        self.prepare_cursor_session(request, session, id, guard, LaunchMode::Create)
            .await
    }
    pub async fn restore_pinned_cursor_session(
        &self,
        request: &PoolRequest<'_>,
        session: &SessionRef,
    ) -> Result<Launch, Error> {
        check_scope(request)?;
        let (id, guard) = self
            .controller()
            .acquire_pinned_session(request, session, true)
            .await?;
        self.prepare_cursor_session(
            request,
            session,
            id,
            guard,
            LaunchMode::RestorePinned {
                session: session.clone(),
            },
        )
        .await
    }
    async fn prepare_cursor_session(
        &self,
        request: &PoolRequest<'_>,
        session: &SessionRef,
        id: AccountProfileId,
        guard: ReservationGuard,
        mode: LaunchMode,
    ) -> Result<Launch, Error> {
        let profile = self
            .controller()
            .store()
            .load_profile(id)
            .await?
            .filter(|p| p.credential == request.scope.eligibility)
            .ok_or(ControllerError::OutsideScope)?;
        let spec = self
            .cursor
            .prepare_session(&profile, request.requester, session, mode)
            .await?;
        Ok((id, spec, guard))
    }
    pub fn confirm_cursor_door_ready(
        &self,
        session: &SessionRef,
        spec: &CursorLaunchSpec,
    ) -> Result<(), Error> {
        Ok(self.cursor.confirm_session_ready(session, spec)?)
    }
    pub fn fail_cursor_door_start(
        &self,
        id: AccountProfileId,
        epoch: DoorEpoch,
    ) -> Result<(), Error> {
        Ok(self.cursor.fail_session_start(id, epoch)?)
    }
    pub fn on_cursor_door_crashed(
        &self,
        id: AccountProfileId,
        epoch: DoorEpoch,
    ) -> Result<(), Error> {
        Ok(self.cursor.on_door_crashed(id, epoch)?)
    }
    pub fn validate_cursor_prompt_dispatch(
        &self,
        session: &SessionRef,
        id: AccountProfileId,
        epoch: DoorEpoch,
    ) -> Result<(), Error> {
        Ok(self.cursor.validate_prompt_dispatch(session, id, epoch)?)
    }
    pub fn is_cursor_epoch_alive(
        &self,
        id: AccountProfileId,
        epoch: DoorEpoch,
    ) -> Result<bool, Error> {
        Ok(self.cursor.lifecycle()?.is_epoch_alive(id, epoch))
    }
    pub fn cursor_runtime_status(
        &self,
        id: AccountProfileId,
    ) -> Result<(bool, Option<i64>), Error> {
        Ok(self.cursor.runtime_status(id)?)
    }
    pub async fn record_cursor_rate_limit_response(
        &self,
        request: &PoolRequest<'_>,
        id: AccountProfileId,
        bytes: &[u8],
    ) -> Result<(), Error> {
        check_scope(request)?;
        let quota = parse_cursor_rate_limit_error(bytes, self.cursor.adapter().now_ms())?;
        self.controller()
            .observe_quota(
                request,
                id,
                quota,
                QuotaUpdateKind::SparseIncremental,
                false,
            )
            .await?;
        Ok(())
    }
    pub async fn record_cursor_turn_ok(
        &self,
        request: &PoolRequest<'_>,
        id: AccountProfileId,
    ) -> Result<(), Error> {
        check_scope(request)?;
        let health =
            cursor_account_adapter::observe_runtime_turn_ok(self.cursor.adapter().now_ms());
        self.controller()
            .observe_quota(
                request,
                id,
                health,
                QuotaUpdateKind::AuthoritativeFull,
                false,
            )
            .await?;
        Ok(())
    }
    pub async fn prepare_cursor_startup_launch(
        &self,
        requester: &workspace_ids::PersonId,
        executable: &std::path::Path,
    ) -> Result<CursorLaunchSpec, Error> {
        let profiles = self
            .controller()
            .store()
            .list_profiles(AccountHarnessKind::Cursor)
            .await?;
        Ok(self
            .cursor
            .prepare_startup_door(profiles, requester, executable)
            .await?)
    }
    pub fn confirm_cursor_startup_door_ready(&self, spec: &CursorLaunchSpec) -> Result<(), Error> {
        Ok(self.cursor.confirm_startup(spec)?)
    }
}

pub(crate) fn apply_cursor_launch_spec(
    launch: &mut crate::ExternalProviderLaunch,
    spec: &CursorLaunchSpec,
) {
    launch.env_policy = acp_client_runtime::LaunchEnvPolicy::ClearAndAllowlist;
    launch.environment.retain(|(name, _)| {
        matches!(
            name.as_str(),
            "PATH" | "LANG" | "LC_ALL" | "TERM" | "TMPDIR"
        )
    });
    for (key, value) in spec.environment.entries() {
        if !launch.environment.iter().any(|(k, _)| k == key) {
            launch.environment.push((key.clone(), value.clone()));
        }
    }
    let mut args = std::mem::take(&mut launch.arguments).into_iter();
    while let Some(arg) = args.next() {
        if arg == "--plugin-dir" {
            args.next();
        } else if !arg.starts_with("--plugin-dir=") {
            launch.arguments.push(arg);
        }
    }
    let at = launch
        .arguments
        .iter()
        .position(|a| a == "acp")
        .unwrap_or(0);
    launch
        .arguments
        .splice(at..at, spec.arguments.iter().cloned());
}
