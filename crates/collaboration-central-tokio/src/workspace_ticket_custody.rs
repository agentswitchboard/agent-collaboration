//! Native ticket signing-key custody and ticket authority wakes (`sessions/DEL-23`).
//!
//! Custody calls the one core implementation (`ticket_key_custody`) with aws-lc-rs ports, the
//! organization's owning store and the host's KEK document. Without a KEK document every call
//! fails as `KekUnavailable`, so no ticket is issued and no feed opens. Each organization has
//! one wake: every commit that may have appended to its revocation feed bumps it, and every
//! open session reads the durable log after its own cursor when it changes.

use crate::object_storage::ObjectStorage;
use crate::runtime_crypto::{NativeMlDsa65, NativeMlDsa65SigningKey, NativeSeedKeyWrap};
use collaboration_central_core::ticket_authority_feed::TicketCustodyPort;
use collaboration_central_core::ticket_key_custody::{
    IssuedTicket, TicketIssuanceClaims, TicketKeyCustodyError, TicketKeyOwnerCache,
    ValidatedKeySetSnapshot, issue_workspace_capability_ticket, read_validated_key_set_snapshot,
};
use collaboration_central_core::ticket_key_envelope::{EnvelopeCustodyError, KekDocument};
use fleet_identity_protocol::OrganizationId;
use fleet_runtime_ports::{Clock, IdSource, SyncTime};
use futures_util::future::BoxFuture;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use tokio::sync::watch;
use uuid::Uuid;

/// The host's KEK document, installed by its operator; shared by every organization.
#[derive(Clone, Default)]
pub(crate) struct TicketKeyDocument(Arc<RwLock<Option<Arc<KekDocument>>>>);

impl TicketKeyDocument {
    pub(crate) fn install(&self, document: KekDocument) {
        *self.0.write().unwrap_or_else(PoisonError::into_inner) = Some(Arc::new(document));
    }

    pub(crate) fn current(&self) -> Option<Arc<KekDocument>> {
        self.0
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// One wake per organization's revocation feed.
#[derive(Clone, Default)]
pub(crate) struct TicketFeedWakes(Arc<Mutex<BTreeMap<OrganizationId, Arc<watch::Sender<u64>>>>>);

impl TicketFeedWakes {
    fn sender(&self, organization: &OrganizationId) -> Arc<watch::Sender<u64>> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(organization.clone())
            .or_insert_with(|| Arc::new(watch::channel(0).0))
            .clone()
    }

    /// Wakes every open session of `organization`.
    pub(crate) fn wake(&self, organization: &OrganizationId) {
        self.sender(organization)
            .send_modify(|count| *count = count.wrapping_add(1));
    }

    /// A receiver registered before a session reads its snapshot.
    pub(crate) fn subscribe(&self, organization: &OrganizationId) -> watch::Receiver<u64> {
        self.sender(organization).subscribe()
    }
}

#[derive(Clone)]
struct SharedClock(Arc<dyn Clock>);

impl Clock for SharedClock {
    fn now(&self) -> SyncTime {
        self.0.now()
    }
}

struct SharedIds(Arc<dyn IdSource>);

impl IdSource for SharedIds {
    fn new_id(&self) -> Uuid {
        self.0.new_id()
    }
}

/// One organization's custody over its owning store.
pub(crate) struct NativeTicketCustody {
    storage: Arc<ObjectStorage>,
    document: TicketKeyDocument,
    cache: TicketKeyOwnerCache<NativeMlDsa65SigningKey>,
    organization: OrganizationId,
    clock: SharedClock,
    ids: SharedIds,
}

impl NativeTicketCustody {
    pub(crate) fn new(
        storage: Arc<ObjectStorage>,
        document: TicketKeyDocument,
        organization: OrganizationId,
        clock: Arc<dyn Clock>,
        ids: Arc<dyn IdSource>,
    ) -> Self {
        Self {
            storage,
            document,
            cache: TicketKeyOwnerCache::new(),
            organization,
            clock: SharedClock(clock),
            ids: SharedIds(ids),
        }
    }

    fn keys(&self) -> Result<Arc<KekDocument>, TicketKeyCustodyError> {
        self.document
            .current()
            .ok_or(TicketKeyCustodyError::Custody {
                kid: String::new(),
                error: EnvelopeCustodyError::KekUnavailable,
            })
    }
}

impl TicketCustodyPort for NativeTicketCustody {
    fn issue(
        &self,
        claims: TicketIssuanceClaims,
    ) -> BoxFuture<'_, Result<IssuedTicket, TicketKeyCustodyError>> {
        Box::pin(async move {
            let keys = self.keys()?;
            issue_workspace_capability_ticket(
                self.storage.as_ref(),
                Some(&self.cache),
                &NativeMlDsa65,
                &NativeSeedKeyWrap,
                &keys,
                &self.organization,
                &claims,
                &self.clock,
                &self.ids,
            )
            .await
        })
    }

    fn published_keys(
        &self,
    ) -> BoxFuture<'_, Result<ValidatedKeySetSnapshot, TicketKeyCustodyError>> {
        Box::pin(async move {
            let keys = self.keys()?;
            read_validated_key_set_snapshot(
                self.storage.as_ref(),
                Some(&self.cache),
                &NativeMlDsa65,
                &NativeSeedKeyWrap,
                &keys,
                &self.organization,
            )
            .await
        })
    }
}
