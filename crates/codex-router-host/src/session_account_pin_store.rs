#![deny(clippy::wildcard_enum_match_arm)]
use collaboration_protocol::{SessionRef as ProviderRef, UuidIdentity};
use std::sync::{Arc, RwLock};
use switchboard_account_contracts::{
    AccountHarnessKind, AccountProfileId, AccountProfileStorePort, AdapterPortError as Error,
    SessionPinStorePort,
};
use switchboard_account_store::AccountStore;
use switchboard_session_store::ProviderOperationStore;
use tokio::sync::Mutex;
use workspace_ids::{MachineId, SessionRef};

#[derive(Clone)]
pub struct ProviderSessionAccountPinStore {
    pub(crate) store: Arc<Mutex<ProviderOperationStore>>,
    pub(crate) service_id: UuidIdentity,
    pub(crate) machine: MachineId,
    /// The account store the controller opened, bound at composition. Every clone
    /// shares it; until one is bound, every pin read and write refuses. A later
    /// composition (a restarted runtime) binds the store it opened in its place.
    profiles: Arc<RwLock<Option<Arc<AccountStore>>>>,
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
            profiles: Arc::default(),
        }
    }

    /// Share the controller's account store so pins can check each profile's harness.
    pub(crate) fn bind_profiles(&self, profiles: Arc<AccountStore>) -> Result<(), Error> {
        *self.profiles.write().map_err(|_| Error::Unavailable)? = Some(profiles);
        Ok(())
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

    fn session_harness(target: &ProviderRef) -> Result<AccountHarnessKind, Error> {
        AccountHarnessKind::from_canonical_endpoint_id(&String::from(
            target.endpoint.endpoint_id.clone(),
        ))
        .ok_or(Error::NotSupported)
    }

    /// A session takes profiles only from the harness its own endpoint runs. A
    /// Claude profile never pins onto a Codex session, nor the reverse.
    pub(crate) async fn require_session_harness(
        &self,
        session: &SessionRef,
        harness: AccountHarnessKind,
    ) -> Result<(), Error> {
        let target = self.target(session).await?;
        if Self::session_harness(&target)? == harness {
            Ok(())
        } else {
            Err(Error::NotSupported)
        }
    }

    async fn require_profile_harness(
        &self,
        target: &ProviderRef,
        profile: AccountProfileId,
    ) -> Result<(), Error> {
        let profiles = self
            .profiles
            .read()
            .map_err(|_| Error::Unavailable)?
            .clone()
            .ok_or(Error::Unavailable)?;
        let harness = profiles
            .load_profile(profile)
            .await?
            .ok_or(Error::Unavailable)?
            .harness;
        if harness == Self::session_harness(target)? {
            Ok(())
        } else {
            Err(Error::NotSupported)
        }
    }
}

impl SessionPinStorePort for ProviderSessionAccountPinStore {
    /// A stored pin naming another harness's profile is refused, never honoured.
    async fn pinned_profile(
        &self,
        session: &SessionRef,
    ) -> Result<Option<AccountProfileId>, Error> {
        let target = self.target(session).await?;
        let pinned = self
            .store
            .lock()
            .await
            .account_profile_pin(&target)
            .await
            .map_err(|_| Error::Unavailable)?
            .map(AccountProfileId::from_uuid)
            .transpose()
            .map_err(|_| Error::Unavailable)?;
        if let Some(profile) = pinned {
            self.require_profile_harness(&target, profile).await?;
        }
        Ok(pinned)
    }
    async fn pin_if_absent(
        &self,
        session: &SessionRef,
        profile: AccountProfileId,
    ) -> Result<AccountProfileId, Error> {
        let target = self.target(session).await?;
        self.require_profile_harness(&target, profile).await?;
        let winner = self
            .store
            .lock()
            .await
            .pin_account_profile_if_absent(&target, profile.as_uuid())
            .await
            .map_err(|_| Error::Unavailable)?;
        let winner = AccountProfileId::from_uuid(winner).map_err(|_| Error::Unavailable)?;
        if winner != profile {
            self.require_profile_harness(&target, winner).await?;
        }
        Ok(winner)
    }
}
#[cfg(test)]
#[path = "session_account_pin_store_test.rs"]
mod tests;
