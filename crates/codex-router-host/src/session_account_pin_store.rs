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
    accounts:
        Arc<tokio::sync::OnceCell<(std::path::PathBuf, switchboard_account_store::AccountStore)>>,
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
    pub(crate) async fn bind_accounts(&self, path: &std::path::Path) -> Result<(), Error> {
        let path = path.canonicalize().map_err(|_| Error::Unavailable)?;
        let (bound, _) = self
            .accounts
            .get_or_try_init(|| async {
                let store = switchboard_account_store::AccountStore::open(&path)
                    .await
                    .map_err(|_| Error::Unavailable)?;
                Ok::<_, Error>((path.clone(), store))
            })
            .await?;
        if *bound != path {
            return Err(Error::Unavailable);
        }
        Ok(())
    }
    async fn validate_profile(
        &self,
        target: &ProviderRef,
        id: AccountProfileId,
    ) -> Result<AccountProfileId, Error> {
        let profile = self
            .accounts
            .get()
            .ok_or(Error::Unavailable)?
            .1
            .load_profile(id)
            .await?
            .ok_or(Error::Unavailable)?;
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
    match String::from(target.endpoint.endpoint_id.clone()).as_str() {
        "codex-local" => Ok(AccountHarnessKind::Codex),
        "cursor-local" => Ok(AccountHarnessKind::Cursor),
        "grok-local" => Ok(AccountHarnessKind::GrokBuild),
        "claude-local" => Ok(AccountHarnessKind::Claude),
        "antigravity-local" => Ok(AccountHarnessKind::Antigravity),
        _ => Err(Error::NotSupported),
    }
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
