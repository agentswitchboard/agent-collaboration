#![deny(clippy::wildcard_enum_match_arm)]
use crate::{HarnessAccountsRuntime, provider_cache_warm::WarmAccountPinGate};
use collaboration_runtime::provider_cache_warm::WarmPromptRefused;
use switchboard_account_contracts::{
    AccountProfileId, AccountProfileStorePort, AccountRouterHookPort, CredentialClass,
    ExhaustionScope,
};
use switchboard_account_controller::{AccountAdapterRegistry, PoolRequest, ReservationGuard};
use workspace_ids::SessionRef;

impl<R: AccountAdapterRegistry, H: AccountRouterHookPort> WarmAccountPinGate
    for HarnessAccountsRuntime<R, H>
{
    fn acquire_warm_pin<'a>(
        &'a self,
        target: &'a collaboration_protocol::SessionRef,
    ) -> futures_util::future::BoxFuture<'a, Result<Option<ReservationGuard>, WarmPromptRefused>>
    {
        Box::pin(async move {
            let raw = self
                .pins
                .store
                .lock()
                .await
                .account_profile_pin(target)
                .await
                .map_err(|_| WarmPromptRefused)?;
            let Some(raw) = raw else { return Ok(None) };
            let id = AccountProfileId::from_uuid(raw).map_err(|_| WarmPromptRefused)?;
            let session = SessionRef {
                machine_id: self.pins.machine.clone(),
                session_id: String::from(target.session_id.clone())
                    .parse()
                    .map_err(|_| WarmPromptRefused)?,
            };
            if self
                .pins
                .target(&session)
                .await
                .map_err(|_| WarmPromptRefused)?
                != *target
            {
                return Err(WarmPromptRefused);
            }
            let profile = self
                .controller()
                .store()
                .load_profile(id)
                .await
                .map_err(|_| WarmPromptRefused)?
                .ok_or(WarmPromptRefused)?;
            let scope = ExhaustionScope {
                machine_id: session.machine_id.clone(),
                harness: profile.harness,
                eligibility: profile.credential,
            };
            let CredentialClass::Personal { owner_person_id } = &scope.eligibility else {
                return Err(WarmPromptRefused);
            };
            let request = PoolRequest {
                scope: &scope,
                requester: owner_person_id,
                limit_id: None,
                active_sessions: &[],
            };
            let (pin, guard) = self
                .acquire_cache_warm_pin(&request, &session)
                .await
                .map_err(|_| WarmPromptRefused)?;
            if pin != id {
                return Err(WarmPromptRefused);
            }
            Ok(Some(guard))
        })
    }
}
