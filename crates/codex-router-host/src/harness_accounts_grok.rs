use crate::{HarnessAccountsError as Error, HarnessAccountsRuntime};
use grok_account_adapter::{GrokLaunchSpec, parse_grok_rate_limit_error};
use switchboard_account_contracts::{
    AccountHarnessKind, AccountProfileId, AccountProfileStorePort, AccountRouterHookPort,
    DoorEpoch, LaunchMode, QuotaUpdateKind,
};
use switchboard_account_controller::{
    AccountAdapterRegistry, ControllerError, PoolRequest, ReservationGuard,
};
use workspace_ids::SessionRef;

type Launch = (AccountProfileId, GrokLaunchSpec, ReservationGuard);
fn check_scope(request: &PoolRequest<'_>) -> Result<(), Error> {
    if request.scope.harness != AccountHarnessKind::GrokBuild {
        return Err(ControllerError::OutsideScope.into());
    }
    Ok(())
}
impl<R: AccountAdapterRegistry, H: AccountRouterHookPort> HarnessAccountsRuntime<R, H> {
    pub async fn select_and_pin_grok_session(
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
        self.prepare_grok_session(request, session, id, guard, LaunchMode::Create)
            .await
    }
    pub async fn restore_pinned_grok_session(
        &self,
        request: &PoolRequest<'_>,
        session: &SessionRef,
    ) -> Result<Launch, Error> {
        check_scope(request)?;
        let (id, guard) = self
            .controller()
            .acquire_pinned_session(request, session, true)
            .await?;
        self.prepare_grok_session(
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
    async fn prepare_grok_session(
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
            .filter(|p| {
                p.profile_id == id
                    && p.harness == request.scope.harness
                    && p.owner_person_id == request.scope.owner_person_id
            })
            .ok_or(ControllerError::OutsideScope)?;
        let spec = self
            .grok
            .prepare_session(&profile, request.requester, session, mode)
            .await?;
        Ok((id, spec, guard))
    }
    pub fn confirm_grok_door_ready(
        &self,
        session: &SessionRef,
        spec: &GrokLaunchSpec,
    ) -> Result<(), Error> {
        Ok(self.grok.confirm_session_ready(session, spec)?)
    }
    pub fn fail_grok_door_start(
        &self,
        id: AccountProfileId,
        epoch: DoorEpoch,
    ) -> Result<(), Error> {
        Ok(self.grok.fail_session_start(id, epoch)?)
    }
    pub fn on_grok_door_crashed(
        &self,
        id: AccountProfileId,
        epoch: DoorEpoch,
    ) -> Result<(), Error> {
        Ok(self.grok.on_door_crashed(id, epoch)?)
    }
    pub fn validate_grok_prompt_dispatch(
        &self,
        session: &SessionRef,
        id: AccountProfileId,
        epoch: DoorEpoch,
    ) -> Result<(), Error> {
        Ok(self.grok.validate_prompt_dispatch(session, id, epoch)?)
    }
    pub fn grok_runtime_status(&self, id: AccountProfileId) -> Result<(bool, Option<i64>), Error> {
        Ok(self.grok.runtime_status(id)?)
    }
    pub async fn record_grok_rate_limit_response(
        &self,
        request: &PoolRequest<'_>,
        id: AccountProfileId,
        bytes: &[u8],
    ) -> Result<(), Error> {
        check_scope(request)?;
        let quota = parse_grok_rate_limit_error(bytes, self.grok.adapter().now_ms())?;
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
    pub async fn record_grok_usage_probe(
        &self,
        request: &PoolRequest<'_>,
        id: AccountProfileId,
        bytes: &[u8],
    ) -> Result<(), Error> {
        check_scope(request)?;
        let quota =
            grok_account_adapter::parse_grok_usage_json(bytes, self.grok.adapter().now_ms())?;
        self.controller()
            .observe_quota(request, id, quota, QuotaUpdateKind::AuthoritativeFull, true)
            .await?;
        Ok(())
    }
}
