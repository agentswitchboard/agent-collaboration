//! Workerd ticket signing-key custody for one organization (`sessions/DEL-23`).
//!
//! Custody calls the one core implementation (`ticket_key_custody`) with WebCrypto ports, the
//! organization's Durable Object store behind the same serialized custody gate every other
//! custody write takes, and the `TICKET_KEY_WRAP_KEKS` secret. Without that secret every call
//! fails as `KekUnavailable`, so no ticket is issued and no feed opens.

use crate::kek_ledger_object::{DoStatementStore, load_kek_document_from_env};
use crate::runtime_crypto::{WorkerMlDsa65, WorkerMlDsa65SigningKey, WorkerSeedKeyWrap};
use crate::worker_clock::WorkspaceClock;
use collaboration_central_core::ticket_authority_feed::TicketCustodyPort;
use collaboration_central_core::ticket_key_custody::{
    IssuedTicket, TicketIssuanceClaims, TicketKeyCustodyError, TicketKeyOwnerCache,
    ValidatedKeySetSnapshot, issue_workspace_capability_ticket, read_validated_key_set_snapshot,
};
use collaboration_central_core::ticket_key_envelope::{EnvelopeCustodyError, KekDocument};
use fleet_identity_protocol::OrganizationId;
use fleet_runtime::ClockIds;
use futures_util::future::BoxFuture;
use futures_util::lock::Mutex;
use sqlx_durable_object::DoConnection;
use std::sync::Arc;
use worker::Env;
use worker::send::{SendFuture, SendWrapper};

/// Where the custody reads its KEK document: the Worker secret, read on every call so a
/// rotated secret applies at once, and in the test bundle its override first.
pub(crate) struct KekSource {
    pub(crate) env: Arc<SendWrapper<Env>>,
    #[cfg(feature = "test-support")]
    pub(crate) test_override: SendWrapper<std::rc::Rc<std::cell::RefCell<Option<String>>>>,
}

impl KekSource {
    fn document(&self) -> Result<KekDocument, TicketKeyCustodyError> {
        let unavailable = |_| TicketKeyCustodyError::Custody {
            kid: String::new(),
            error: EnvelopeCustodyError::KekUnavailable,
        };
        #[cfg(feature = "test-support")]
        if let Some(raw) = self.test_override.borrow().as_deref() {
            return KekDocument::parse_json(raw).map_err(unavailable);
        }
        load_kek_document_from_env(&self.env).map_err(unavailable)
    }
}

/// One organization's custody over its Durable Object store.
pub(crate) struct WorkerTicketCustody {
    connection: SendWrapper<DoConnection>,
    custody_gate: Arc<Mutex<()>>,
    keks: KekSource,
    cache: TicketKeyOwnerCache<WorkerMlDsa65SigningKey>,
    organization: OrganizationId,
    clock: WorkspaceClock,
    ids: Arc<ClockIds<WorkspaceClock>>,
}

impl WorkerTicketCustody {
    pub(crate) fn new(
        connection: DoConnection,
        custody_gate: Arc<Mutex<()>>,
        keks: KekSource,
        organization: OrganizationId,
        clock: WorkspaceClock,
        ids: Arc<ClockIds<WorkspaceClock>>,
    ) -> Self {
        Self {
            connection: SendWrapper::new(connection),
            custody_gate,
            keks,
            cache: TicketKeyOwnerCache::new(),
            organization,
            clock,
            ids,
        }
    }
}

impl TicketCustodyPort for WorkerTicketCustody {
    fn issue(
        &self,
        claims: TicketIssuanceClaims,
    ) -> BoxFuture<'_, Result<IssuedTicket, TicketKeyCustodyError>> {
        Box::pin(SendFuture::new(async move {
            let keks = self.keks.document()?;
            let store = DoStatementStore::with_gate(&self.connection, &self.custody_gate);
            issue_workspace_capability_ticket(
                &store,
                Some(&self.cache),
                &WorkerMlDsa65,
                &WorkerSeedKeyWrap,
                &keks,
                &self.organization,
                &claims,
                &self.clock,
                self.ids.as_ref(),
            )
            .await
        }))
    }

    fn published_keys(
        &self,
    ) -> BoxFuture<'_, Result<ValidatedKeySetSnapshot, TicketKeyCustodyError>> {
        Box::pin(SendFuture::new(async move {
            let keks = self.keks.document()?;
            let store = DoStatementStore::with_gate(&self.connection, &self.custody_gate);
            read_validated_key_set_snapshot(
                &store,
                Some(&self.cache),
                &WorkerMlDsa65,
                &WorkerSeedKeyWrap,
                &keks,
                &self.organization,
            )
            .await
        }))
    }
}
