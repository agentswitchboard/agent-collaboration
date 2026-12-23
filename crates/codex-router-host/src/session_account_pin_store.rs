#![deny(clippy::wildcard_enum_match_arm)]
use collaboration_protocol::{SessionRef as ProviderRef, UuidIdentity};
use std::sync::Arc;
use switchboard_account_contracts::{
    AccountHarnessKind, AccountProfileId, AccountProfileStorePort, AdapterPortError as Error,
    SessionPinStorePort,
};
use switchboard_session_store::ProviderOperationStore;
use tokio::sync::Mutex;
use workspace_ids::{MachineId, SessionRef};

#[derive(Clone)]
pub struct ProviderSessionAccountPinStore {
    pub(crate) store: Arc<Mutex<ProviderOperationStore>>,
    pub(crate) service_id: UuidIdentity,
    pub(crate) machine: MachineId,
    accounts: Arc<std::sync::Mutex<std::sync::Weak<switchboard_account_store::AccountStore>>>,
}
impl ProviderSessionAccountPinStore {
    pub fn new(
        store: Arc<Mutex<ProviderOperationStore>>,
        service_id: UuidIdentity,
        machine: MachineId,
    ) -> Self {
        Self {
            store,
            service_id,
            machine,
            accounts: Arc::default(),
        }
    }
    pub(crate) fn bind_accounts(
        &self,
        store: std::sync::Weak<switchboard_account_store::AccountStore>,
    ) -> Result<(), Error> {
        let mut bound = self.accounts.lock().map_err(|_| Error::Unavailable)?;
        if bound.upgrade().is_some() {
            return Err(Error::Unavailable);
        }
        *bound = store;
        Ok(())
    }
    async fn validate_profile(
        &self,
        target: &ProviderRef,
        id: AccountProfileId,
    ) -> Result<AccountProfileId, Error> {
        let accounts = self
            .accounts
            .lock()
            .map_err(|_| Error::Unavailable)?
            .upgrade()
            .ok_or(Error::Unavailable)?;
        let profile = accounts.load_profile(id).await?.ok_or(Error::Unavailable)?;
        if profile.harness != endpoint_harness(target)? {
            return Err(Error::NotSupported);
        }
        Ok(id)
    }
    pub(crate) async fn target(&self, session: &SessionRef) -> Result<ProviderRef, Error> {
        if session.machine_id != self.machine {
            return Err(Error::Unavailable);
        }
        let mut store = self.store.lock().await;
        let target = match store
            .session_target(&session.session_id)
            .await
            .map_err(|_| Error::Unavailable)?
        {
            Some(target) => target,
            None => {
                let central = workspace_ids::CentralSessionId::try_from(
                    session.session_id.as_str().to_owned(),
                )
                .map_err(|_| Error::Unavailable)?;
                store
                    .session_target_by_central_id(&central, &self.machine)
                    .await
                    .map_err(|_| Error::Unavailable)?
                    .ok_or(Error::Unavailable)?
            }
        };
        if target.endpoint.service_id != self.service_id {
            return Err(Error::Unavailable);
        }
        Ok(target)
    }
}

fn endpoint_harness(target: &ProviderRef) -> Result<AccountHarnessKind, Error> {
    AccountHarnessKind::from_canonical_endpoint_id(&String::from(
        target.endpoint.endpoint_id.clone(),
    ))
    .ok_or(Error::NotSupported)
}
impl SessionPinStorePort for ProviderSessionAccountPinStore {
    async fn pinned_profile(
        &self,
        session: &SessionRef,
    ) -> Result<Option<AccountProfileId>, Error> {
        let target = self.target(session).await?;
        endpoint_harness(&target)?;
        let pin = self
            .store
            .lock()
            .await
            .account_profile_pin(&target)
            .await
            .map_err(|_| Error::Unavailable)?
            .map(AccountProfileId::from_uuid)
            .transpose()
            .map_err(|_| Error::Unavailable)?;
        match pin {
            Some(id) => self.validate_profile(&target, id).await.map(Some),
            None => Ok(None),
        }
    }
    async fn pin_if_absent(
        &self,
        session: &SessionRef,
        profile: AccountProfileId,
    ) -> Result<AccountProfileId, Error> {
        let target = self.target(session).await?;
        self.validate_profile(&target, profile).await?;
        let winner = self
            .store
            .lock()
            .await
            .pin_account_profile_if_absent(&target, profile.as_uuid())
            .await
            .map_err(|_| Error::Unavailable)?;
        self.validate_profile(
            &target,
            AccountProfileId::from_uuid(winner).map_err(|_| Error::Unavailable)?,
        )
        .await
    }
}
#[cfg(test)]
#[path = "session_account_pin_store_test.rs"]
mod tests;
