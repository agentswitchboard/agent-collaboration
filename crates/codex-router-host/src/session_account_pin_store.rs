#![deny(clippy::wildcard_enum_match_arm)]
use collaboration_protocol::ProviderKind;
use collaboration_protocol::{SessionRef as ProviderRef, UuidIdentity};
use std::sync::Arc;
use switchboard_account_contracts::{
    AccountHarnessKind, AccountProfileId, AdapterPortError as Error, SessionPinStorePort,
};
use switchboard_session_store::ProviderOperationStore;
use tokio::sync::Mutex;
use workspace_ids::{MachineId, SessionRef};

/// Codex sessions live under the native endpoint, not a provider endpoint.
const CODEX_ENDPOINT_ID: &str = "codex-local";

/// The harness whose sessions a canonical endpoint holds, if it holds account sessions.
fn endpoint_harness(endpoint_id: &str) -> Option<AccountHarnessKind> {
    if endpoint_id == CODEX_ENDPOINT_ID {
        return Some(AccountHarnessKind::Codex);
    }
    ProviderKind::from_canonical_endpoint_id(endpoint_id).map(|provider| match provider {
        ProviderKind::ClaudeCode => AccountHarnessKind::Claude,
        ProviderKind::Cursor => AccountHarnessKind::Cursor,
        ProviderKind::Antigravity => AccountHarnessKind::Antigravity,
    })
}

#[derive(Clone)]
pub struct ProviderSessionAccountPinStore {
    pub(crate) store: Arc<Mutex<ProviderOperationStore>>,
    pub(crate) service_id: UuidIdentity,
    pub(crate) machine: MachineId,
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
        }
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

    /// A session takes profiles only from the harness its own endpoint runs. A
    /// Claude profile never pins onto a Codex session, nor the reverse.
    pub(crate) async fn require_session_harness(
        &self,
        session: &SessionRef,
        harness: AccountHarnessKind,
    ) -> Result<(), Error> {
        let target = self.target(session).await?;
        if endpoint_harness(&String::from(target.endpoint.endpoint_id)) == Some(harness) {
            Ok(())
        } else {
            Err(Error::NotSupported)
        }
    }
}

impl SessionPinStorePort for ProviderSessionAccountPinStore {
    async fn pinned_profile(
        &self,
        session: &SessionRef,
    ) -> Result<Option<AccountProfileId>, Error> {
        let target = self.target(session).await?;
        self.store
            .lock()
            .await
            .account_profile_pin(&target)
            .await
            .map_err(|_| Error::Unavailable)?
            .map(AccountProfileId::from_uuid)
            .transpose()
            .map_err(|_| Error::Unavailable)
    }
    async fn pin_if_absent(
        &self,
        session: &SessionRef,
        profile: AccountProfileId,
    ) -> Result<AccountProfileId, Error> {
        let target = self.target(session).await?;
        let winner = self
            .store
            .lock()
            .await
            .pin_account_profile_if_absent(&target, profile.as_uuid())
            .await
            .map_err(|_| Error::Unavailable)?;
        AccountProfileId::from_uuid(winner).map_err(|_| Error::Unavailable)
    }
}
#[cfg(test)]
#[path = "session_account_pin_store_test.rs"]
mod tests;
