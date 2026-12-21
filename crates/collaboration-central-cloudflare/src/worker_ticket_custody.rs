//! Workerd ticket signing-key custody for one organization (`sessions/DEL-23`).
//!
//! Custody calls the one core implementation (`ticket_key_custody`) with WebCrypto ports, the
//! organization's Durable Object store behind the same serialized custody gate every other
//! custody write takes, and the `TICKET_KEY_WRAP_KEKS` secret. Without that secret signing
//! fails as `KekUnavailable`, so no ticket is issued and no feed opens.

use crate::kek_ledger_object::{
    DoStatementStore, OrgKekFloorSyncGate, WorkerFleetRegistry, load_kek_document_from_env,
};
use crate::runtime_crypto::{WorkerMlDsa65, WorkerMlDsa65SigningKey, WorkerSeedKeyWrap};
use crate::worker_clock::WorkspaceClock;
use central_link_protocol::person_link_rpc::TicketSigningKeyId;
use collaboration_central_core::ticket_authority_feed::TicketCustodyPort;
use collaboration_central_core::ticket_key_custody::{
    GenesisCustody, GenesisStageOutcome, IssuedTicket, TicketIssuanceClaims, TicketKeyCustodyError,
    TicketKeyOwnerCache, ValidatedKeySetSnapshot, issue_workspace_capability_ticket_with_genesis,
    read_validated_key_set_snapshot, stage_genesis_ticket_signing_key_if_pending,
};
use collaboration_central_core::ticket_key_custody_owner_ops::{
    self as owner, OwnerKeyCallContext, OwnerKeyOutcome, OwnerKeyResult,
};
use collaboration_central_core::ticket_key_envelope::{EnvelopeCustodyError, KekDocument};
use fleet_identity_protocol::OrganizationId;
use fleet_runtime::ClockIds;
use futures_util::future::BoxFuture;
use sqlx_durable_object::DoConnection;
use std::ops::ControlFlow;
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
    floor_sync: Arc<OrgKekFloorSyncGate>,
    keks: KekSource,
    on_revocation_feed_advanced: Arc<dyn Fn() + Send + Sync>,
    cache: TicketKeyOwnerCache<WorkerMlDsa65SigningKey>,
    organization: OrganizationId,
    clock: WorkspaceClock,
    ids: Arc<ClockIds<WorkspaceClock>>,
}

impl WorkerTicketCustody {
    pub(crate) fn new(
        connection: DoConnection,
        floor_sync: Arc<OrgKekFloorSyncGate>,
        keks: KekSource,
        organization: OrganizationId,
        clock: WorkspaceClock,
        ids: Arc<ClockIds<WorkspaceClock>>,
        on_revocation_feed_advanced: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        Self {
            connection: SendWrapper::new(connection),
            floor_sync,
            keks,
            on_revocation_feed_advanced,
            cache: TicketKeyOwnerCache::new(),
            organization,
            clock,
            ids,
        }
    }

    async fn prepare_mutation<'a>(
        &'a self,
        ctx: &Arc<OwnerKeyCallContext>,
    ) -> Result<ControlFlow<OwnerKeyOutcome, DoStatementStore<'a>>, TicketKeyCustodyError> {
        let raw_store = self.floor_sync.raw_gated_store(&self.connection);
        match owner::prepare_owner_key_mutation(
            &raw_store,
            &self.organization,
            Arc::clone(ctx),
            &self.clock,
            self.ids.as_ref(),
        )
        .await?
        {
            ControlFlow::Break(outcome) => Ok(ControlFlow::Break(outcome)),
            ControlFlow::Continue(()) => Ok(ControlFlow::Continue(
                self.floor_sync
                    .synced_store(&self.connection, &self.organization)
                    .await?,
            )),
        }
    }

    fn genesis<'a>(
        &'a self,
        store: &'a DoStatementStore<'a>,
        ledger: &'a WorkerFleetRegistry,
        keks: &'a KekDocument,
    ) -> GenesisCustody<
        'a,
        DoStatementStore<'a>,
        WorkerFleetRegistry,
        WorkerMlDsa65,
        WorkerSeedKeyWrap,
        WorkspaceClock,
        ClockIds<WorkspaceClock>,
    > {
        GenesisCustody {
            store,
            ledger,
            signing: &WorkerMlDsa65,
            key_wrap: &WorkerSeedKeyWrap,
            keks,
            organization: &self.organization,
            clock: &self.clock,
            ids: self.ids.as_ref(),
        }
    }
}

impl TicketCustodyPort for WorkerTicketCustody {
    fn list_owner_keys(&self) -> BoxFuture<'_, OwnerKeyResult> {
        Box::pin(SendFuture::new(async move {
            let store = DoStatementStore::new(&self.connection);
            Ok(OwnerKeyOutcome::replied(
                owner::list_ticket_signing_keys(&store, &self.organization, &self.clock).await?,
            ))
        }))
    }
    fn owner_stage_key(&self, ctx: OwnerKeyCallContext) -> BoxFuture<'_, OwnerKeyResult> {
        Box::pin(SendFuture::new(async move {
            let result = async {
                let raw_store = self.floor_sync.raw_gated_store(&self.connection);
                let pending = match owner::prepare_owner_stage(
                    &raw_store,
                    &self.organization,
                    ctx,
                    &self.clock,
                    self.ids.as_ref(),
                )
                .await?
                {
                    ControlFlow::Break(outcome) => return Ok(outcome),
                    ControlFlow::Continue(pending) => pending,
                };
                let store = self
                    .floor_sync
                    .synced_store(&self.connection, &self.organization)
                    .await?;
                let keks = self.keks.document()?;
                let ledger = WorkerFleetRegistry::new((**self.keks.env).clone());
                let custody = self.genesis(&store, &ledger, &keks);
                owner::owner_stage_ticket_signing_key(&custody, pending).await
            }
            .await;
            if owner::should_wake_feed(&result) {
                (self.on_revocation_feed_advanced)();
            }
            result
        }))
    }
    fn owner_activate_key(
        &self,
        ctx: OwnerKeyCallContext,
        kid: TicketSigningKeyId,
    ) -> BoxFuture<'_, OwnerKeyResult> {
        Box::pin(SendFuture::new(async move {
            let result = async {
                let ctx = Arc::new(ctx);
                let store = match self.prepare_mutation(&ctx).await? {
                    ControlFlow::Break(outcome) => return Ok(outcome),
                    ControlFlow::Continue(store) => store,
                };
                owner::owner_activate_ticket_signing_key(
                    &store,
                    &self.organization,
                    ctx,
                    kid,
                    &self.clock,
                    self.ids.as_ref(),
                )
                .await
            }
            .await;
            if owner::should_wake_feed(&result) {
                (self.on_revocation_feed_advanced)();
            }
            result
        }))
    }
    fn owner_retire_key(
        &self,
        ctx: OwnerKeyCallContext,
        kid: TicketSigningKeyId,
    ) -> BoxFuture<'_, OwnerKeyResult> {
        Box::pin(SendFuture::new(async move {
            let result = async {
                let ctx = Arc::new(ctx);
                let store = match self.prepare_mutation(&ctx).await? {
                    ControlFlow::Break(outcome) => return Ok(outcome),
                    ControlFlow::Continue(store) => store,
                };
                owner::owner_retire_ticket_signing_key(
                    &store,
                    &self.organization,
                    ctx,
                    kid,
                    &self.clock,
                    self.ids.as_ref(),
                    &self.cache,
                )
                .await
            }
            .await;
            if owner::should_wake_feed(&result) {
                (self.on_revocation_feed_advanced)();
            }
            result
        }))
    }
    fn owner_revoke_key(
        &self,
        ctx: OwnerKeyCallContext,
        kid: TicketSigningKeyId,
    ) -> BoxFuture<'_, OwnerKeyResult> {
        Box::pin(SendFuture::new(async move {
            let result = async {
                let ctx = Arc::new(ctx);
                let store = match self.prepare_mutation(&ctx).await? {
                    ControlFlow::Break(outcome) => return Ok(outcome),
                    ControlFlow::Continue(store) => store,
                };
                owner::owner_revoke_ticket_signing_key(
                    &store,
                    &self.organization,
                    ctx,
                    kid,
                    &self.clock,
                    self.ids.as_ref(),
                    &self.cache,
                )
                .await
            }
            .await;
            if owner::should_wake_feed(&result) {
                (self.on_revocation_feed_advanced)();
            }
            result
        }))
    }
    fn stage_genesis_if_pending(&self) -> BoxFuture<'_, Result<bool, TicketKeyCustodyError>> {
        Box::pin(SendFuture::new(async move {
            let keks = self.keks.document()?;
            let store = self
                .floor_sync
                .synced_store(&self.connection, &self.organization)
                .await?;
            let ledger = WorkerFleetRegistry::new((**self.keks.env).clone());
            let custody = self.genesis(&store, &ledger, &keks);
            Ok(matches!(
                stage_genesis_ticket_signing_key_if_pending(&custody).await?,
                GenesisStageOutcome::Staged { .. }
            ))
        }))
    }

    fn issue(
        &self,
        claims: TicketIssuanceClaims,
    ) -> BoxFuture<'_, Result<IssuedTicket, TicketKeyCustodyError>> {
        Box::pin(SendFuture::new(async move {
            let keks = self.keks.document()?;
            let store = self
                .floor_sync
                .synced_store(&self.connection, &self.organization)
                .await?;
            let ledger = WorkerFleetRegistry::new((**self.keks.env).clone());
            let custody = self.genesis(&store, &ledger, &keks);
            issue_workspace_capability_ticket_with_genesis(
                &custody,
                Some(&self.cache),
                &claims,
                || (self.on_revocation_feed_advanced)(),
            )
            .await
        }))
    }

    fn published_keys(
        &self,
    ) -> BoxFuture<'_, Result<ValidatedKeySetSnapshot, TicketKeyCustodyError>> {
        Box::pin(SendFuture::new(async move {
            let keks = self.keks.document()?;
            let store = self
                .floor_sync
                .synced_store(&self.connection, &self.organization)
                .await?;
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
