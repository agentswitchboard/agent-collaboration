#![deny(clippy::wildcard_enum_match_arm)]
use crate::{HarnessAccountsRuntime, provider_cache_warm::WarmAccountPinGate};
use collaboration_runtime::provider_cache_warm::WarmPromptRefusalReason;
use switchboard_account_contracts::AccountRouterHookPort;
use switchboard_account_controller::{AccountAdapterRegistry, ReservationGuard};
use workspace_ids::SessionRef;

impl<R: AccountAdapterRegistry, H: AccountRouterHookPort> WarmAccountPinGate
    for HarnessAccountsRuntime<R, H>
{
    fn acquire_warm_pin<'a>(
        &'a self,
        target: &'a collaboration_protocol::SessionRef,
    ) -> futures_util::future::BoxFuture<
        'a,
        Result<Option<ReservationGuard>, WarmPromptRefusalReason>,
    > {
        Box::pin(async move {
            let session = SessionRef {
                machine_id: self.pins.machine.clone(),
                session_id: String::from(target.session_id.clone())
                    .parse()
                    .map_err(|_| WarmPromptRefusalReason::PinGateRefused)?,
            };
            if self
                .pins
                .target(&session)
                .await
                .map_err(|_| WarmPromptRefusalReason::PinGateRefused)?
                != *target
            {
                return Err(WarmPromptRefusalReason::PinGateRefused);
            }
            let Some((id, guard)) = self
                .controller()
                .acquire_cache_warm_pin_for_pinned(&self.pins.machine, &session)
                .await
                .map_err(|_| WarmPromptRefusalReason::PinGateRefused)?
            else {
                return Ok(None);
            };
            self.validate_warm_dispatch(&session, id)
                .await
                .map_err(|_| WarmPromptRefusalReason::PinGateRefused)?;
            Ok(Some(guard))
        })
    }
}
