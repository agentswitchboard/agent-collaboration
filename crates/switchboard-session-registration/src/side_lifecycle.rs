//! Side sessions use the ordinary approval and attachment owners. Only the
//! visibility transition has to survive an uncertain Central acknowledgement.
use super::{
    CALL_BUDGET, ProviderLaunchRegistration, ProviderSessionRegistration,
    RegistrationFailure as Failure,
};
use central_link_protocol::session_lifecycle_rpc::PromoteEphemeralSessionRpc;
use collaboration_protocol::{OperationId, SessionRef};
use fleet_identity_protocol::{PromoteEphemeralSession, PromoteEphemeralSessionReply as Reply};
use std::time::Duration;
use switchboard_message_system::CentralWorkOutcome;
use switchboard_session_store::{
    ProviderOperationStoreError as Error,
    side_session_records::{
        DisposeRejection as Dispose, KeepRejection as Keep, LeaseLifetime, SideOpening,
        SideReceipt as Receipt, StoredSideSession,
    },
};
use switchboard_session_store_contracts::{ProviderRegistrationState, SessionDesiredState};
use tokio_util::{sync::CancellationToken, task::TaskTracker};
use workspace_ids::{AttachmentGeneration, PersonId, RequestId, SessionReadAddress, SideLeaseId};

impl ProviderLaunchRegistration {
    pub async fn register_side_opening(
        self,
        target: SessionRef,
        stopped: &CancellationToken,
        parent: SessionReadAddress,
        owner: PersonId,
        request: RequestId,
    ) -> Result<(), Failure> {
        let registrar = self.registrar.clone();
        let child = SessionReadAddress {
            machine_id: self.attachment.machine_id.clone(),
            session_id: String::from(target.session_id.clone())
                .parse()
                .map_err(|_| Failure::Authority)?,
            attachment_generation: AttachmentGeneration::INITIAL,
        };
        let opening = SideOpening {
            id: OperationId::generate()
                .as_str()
                .parse()
                .map_err(|_| Failure::Store)?,
            lease: OperationId::generate()
                .as_str()
                .parse()
                .map_err(|_| Failure::Store)?,
            request,
            owner,
            workspace: Some(self.attachment.workspace_id.clone()),
            parent,
            child,
            endpoint: target.endpoint.clone(),
        };
        {
            let mut store = registrar.store.lock().await;
            if store
                .has_any_provider_session_record(&opening.child.session_id)
                .await
                .map_err(|_| Failure::Store)?
            {
                return Err(Failure::AlreadyRegistered);
            }
            store
                .reserve_side_binding(&opening, registrar.now_ms())
                .await
                .map_err(|_| Failure::Store)?;
        }
        let result = self.register_opening(target.clone(), stopped).await;
        if result.is_ok() {
            registrar
                .store
                .lock()
                .await
                .confirm_side_binding(&opening, registrar.now_ms())
                .await
                .map_err(|_| Failure::Store)?;
        } else {
            let mut store = registrar.store.lock().await;
            if let Ok(Some(side)) = store.side_session(&target).await {
                store
                    .finish_side_session(&side, None, registrar.now_ms())
                    .await
                    .map_err(|_| Failure::Store)?;
            }
        }
        result
    }
}

impl ProviderSessionRegistration {
    pub async fn side_disposed(&self, target: &SessionRef) -> bool {
        matches!(
            self.store.lock().await.side_session(target).await,
            Ok(Some(StoredSideSession {
                lifetime: LeaseLifetime::Disposed,
                ..
            }))
        )
    }

    pub(super) async fn private_side(&self, target: &SessionRef) -> Result<bool, Failure> {
        Ok(self
            .store
            .lock()
            .await
            .side_session(target)
            .await
            .map_err(|_| Failure::Store)?
            .is_some_and(|side| {
                matches!(
                    side.lifetime,
                    LeaseLifetime::Followed
                        | LeaseLifetime::Unfollowed { .. }
                        | LeaseLifetime::Keeping(_)
                )
            }))
    }

    /// A retry whose predecessor may have reached Central is never rolled
    /// back merely because the retry failed to reach the link.
    async fn promote_side(
        &self,
        target: &SessionRef,
        side: &StoredSideSession,
        fresh: bool,
    ) -> Result<Option<Receipt>, Error> {
        let outcome = if let Ok(link) = self.registered_link() {
            let request = {
                let mut store = self.store.lock().await;
                let Some(ProviderRegistrationState::Registered {
                    binding,
                    attachment,
                }) = store.provider_registration_state(target).await?
                else {
                    return Ok(None);
                };
                if !super::attachment_uses_link(&attachment, &link) {
                    return Ok(None);
                }
                let Some((Receipt::Opened { child, .. }, _)) =
                    store.side_receipt(side.owner(), &side.request).await?
                else {
                    return Err(Error::InvalidRecord);
                };
                PromoteEphemeralSession {
                    session_id: binding.central_session_id,
                    agent_session_id: child.session_id,
                    attachment_generation: fleet_identity_protocol::AttachmentGeneration::try_from(
                        child.attachment_generation.get(),
                    )
                    .map_err(|_| Error::InvalidRecord)?,
                }
            };
            let reply = self
                .calls
                .call_on::<PromoteEphemeralSessionRpc>(
                    &link,
                    link.enrollment().organization_id.clone(),
                    request,
                    self.clock.monotonic_now().after(CALL_BUDGET),
                )
                .await;
            match reply {
                CentralWorkOutcome::Answered(Reply::Promoted {} | Reply::AlreadyPromoted {}) => {
                    Some(true)
                }
                CentralWorkOutcome::Answered(Reply::NotFound {} | Reply::NotPermitted {}) => {
                    Some(false)
                }
                CentralWorkOutcome::AnswerLost(_) => None,
                CentralWorkOutcome::RefusedByCentral(_)
                | CentralWorkOutcome::RefusedByLink(_)
                | CentralWorkOutcome::NotReached(_) => fresh.then_some(false),
            }
        } else {
            fresh.then_some(false)
        };
        let Some(promoted) = outcome else {
            return Ok(None);
        };
        let mut store = self.store.lock().await;
        store.flush_side_disconnects().await?;
        let followed = store.side_followed(side);
        let reply = store
            .settle_side_keep(side, promoted, followed, self.now_ms())
            .await?;
        if !promoted
            && store.session_desired_state_by_id(&side.parent).await?
                == Some(SessionDesiredState::Archived)
        {
            store.finish_side_session(side, None, self.now_ms()).await?;
        }
        Ok(Some(reply))
    }

    pub async fn reconcile_side_keep(&self, target: &SessionRef) -> Result<(), Error> {
        let _guard = self.session_controls.explicit(target).await;
        let side = self.store.lock().await.side_session(target).await?;
        if let Some(side) = side
            && matches!(side.lifetime, LeaseLifetime::Keeping(_))
        {
            self.promote_side(target, &side, false).await?;
        }
        Ok(())
    }

    pub async fn change_side_session(
        &self,
        target: &SessionRef,
        child: &SessionReadAddress,
        person: &PersonId,
        lease: &SideLeaseId,
        request: &RequestId,
        keep: bool,
    ) -> Result<Receipt, Error> {
        let _guard = self.session_controls.explicit(target).await;
        let mut store = self.store.lock().await;
        store.flush_side_disconnects().await?;
        let row = store.side_session(target).await?;
        let now = self.now_ms();
        let denied = |k, d| {
            if keep {
                Receipt::KeepRefused(k)
            } else {
                Receipt::DisposeRefused(d)
            }
        };
        let reject = match &row {
            None => Some(denied(Keep::NotEphemeral, Dispose::NotEphemeral)),
            Some(s) if s.owner() != person => Some(denied(Keep::NotFound, Dispose::NotFound)),
            Some(s) if !s.matches_lease(person, Some(lease)) => {
                Some(denied(Keep::WrongLease, Dispose::WrongLease))
            }
            _ => None,
        };
        let prior = store.side_receipt(person, request).await?;
        if let Some((result, _)) = &prior {
            match (result, keep) {
                (Receipt::Kept { session } | Receipt::KeepPending { child: session }, true)
                    if session == child => {}
                (Receipt::DisposeRefused(_) | Receipt::Disposed, false)
                | (Receipt::KeepRefused(_), true) => {}
                _ => return Err(Error::TransitionConflict),
            }
        }
        if let Some(answer) = reject {
            if prior.is_none() {
                store
                    .record_side_rejection(person, request, &answer, now)
                    .await?;
            }
            return Ok(answer);
        }
        let side = row.ok_or(Error::NotFound)?;
        let Some((
            Receipt::Opened {
                child: original, ..
            },
            _,
        )) = store.side_receipt(person, &side.request).await?
        else {
            return Err(Error::InvalidRecord);
        };
        if original != *child {
            return Ok(denied(Keep::NotFound, Dispose::NotFound));
        }
        if let Some((answer, _)) = &prior
            && !matches!(answer, Receipt::KeepPending { .. })
        {
            return Ok(answer.clone());
        }
        let pending = matches!(side.lifetime, LeaseLifetime::Keeping(_));
        let answer = match (&side.lifetime, keep) {
            (LeaseLifetime::Kept, true) => Receipt::Kept {
                session: child.clone(),
            },
            (LeaseLifetime::Kept, false) => Receipt::DisposeRefused(Dispose::Kept),
            (LeaseLifetime::Disposed, true) => Receipt::KeepRefused(Keep::AlreadyDisposed),
            (LeaseLifetime::Disposed, false) => Receipt::Disposed,
            (LeaseLifetime::Keeping(_), false) => Receipt::DisposeRefused(Dispose::KeepInProgress),
            (_, false) => {
                let reply = Receipt::Disposed;
                store
                    .finish_side_session(&side, Some((request, &reply)), now)
                    .await?;
                return Ok(reply);
            }
            (_, true) if !side.permits_access(person, Some(lease), now) => {
                Receipt::KeepRefused(Keep::AlreadyDisposed)
            }
            (_, true) => {
                if prior.is_none() {
                    store.begin_side_keep(&side, child, request, now).await?;
                }
                let current = store.side_session(target).await?.ok_or(Error::NotFound)?;
                drop(store);
                return Ok(self
                    .promote_side(target, &current, !pending)
                    .await?
                    .unwrap_or_else(|| Receipt::KeepPending {
                        child: child.clone(),
                    }));
            }
        };
        if matches!(answer, Receipt::Kept { .. } | Receipt::Disposed) {
            store
                .record_side_replay(&side, request, &answer, now)
                .await?;
        } else {
            store
                .record_side_rejection(person, request, &answer, now)
                .await?;
        }
        Ok(answer)
    }

    pub(super) async fn start_side_recovery<F: std::future::Future<Output = ()> + Send>(
        &self,
        stop: CancellationToken,
        tasks: &TaskTracker,
        retire: impl Fn(SessionRef) -> F + Send + Sync + 'static,
    ) -> Result<(), Failure> {
        let (wake, mut cleanup) = {
            let mut store = self.store.lock().await;
            store
                .restart_side_follows(self.now_ms())
                .await
                .map_err(|_| Failure::Store)?;
            let due = store
                .sweep_side_sessions(self.now_ms())
                .await
                .map_err(|_| Failure::Store)?;
            (store.side_wake(), due)
        };
        let owner = self.clone();
        tasks.spawn(async move {
            let mut links = owner.calls.subscribe_registered_link();
            let run = async {
                loop {
                    if let Ok(mut due) = owner
                        .store
                        .lock()
                        .await
                        .sweep_side_sessions(owner.now_ms())
                        .await
                    {
                        cleanup.append(&mut due);
                    }
                    let mut pending = Vec::new();
                    for target in cleanup.drain(..) {
                        retire(target.clone()).await;
                        if owner
                            .archive_session(&target, AttachmentGeneration::INITIAL)
                            .await
                            .is_err()
                        {
                            pending.push(target);
                        }
                    }
                    cleanup = pending;
                    if owner.registered_link().is_ok() {
                        let rows = owner.store.lock().await.pending_side_keeps().await;
                        if let Ok(rows) = rows {
                            for target in rows {
                                if owner.reconcile_side_keep(&target).await.is_err() {
                                    tracing::warn!("side promotion reconciliation unavailable");
                                }
                            }
                        }
                    }
                    tokio::select! {
                        ()=wake.notified()=>{},
                        result=links.changed()=>if result.is_err(){break;},
                        ()=owner.clock.sleep_for(Duration::from_secs(1))=>{}
                    }
                }
            };
            tokio::select! {()=stop.cancelled()=>{},()=run=>{}}
        });
        Ok(())
    }
}

impl ProviderSessionRegistration {
    pub async fn side_rejection(
        &self,
        person: &PersonId,
        request: &RequestId,
        answer: Receipt,
    ) -> Result<Receipt, Error> {
        self.store
            .lock()
            .await
            .record_side_rejection(person, request, &answer, self.now_ms())
            .await?;
        Ok(answer)
    }

    pub async fn side_result(
        &self,
        parent_or_child: &SessionReadAddress,
        person: &PersonId,
        request: &RequestId,
    ) -> Result<
        Option<(
            Receipt,
            Option<switchboard_session_store::side_session_records::SideSessionState>,
        )>,
        Error,
    > {
        let mut store = self.store.lock().await;
        let Some((answer, state)) = store.side_receipt(person, request).await? else {
            return Ok(None);
        };
        let child = match &answer {
            Receipt::Opened { child, parent, .. }
                if parent == parent_or_child || child == parent_or_child =>
            {
                child
            }
            Receipt::KeepPending { child } if child == parent_or_child => child,
            Receipt::Kept { session } if session == parent_or_child => session,
            Receipt::ForkFailed(_)
            | Receipt::ForkRefused(_)
            | Receipt::KeepRefused(_)
            | Receipt::DisposeRefused(_)
            | Receipt::Disposed => return Ok(Some((answer, state))),
            _ => return Ok(None),
        };
        let Some(target) = store.session_target(&child.session_id).await? else {
            return Ok(Some((answer, state)));
        };
        drop(store);
        self.reconcile_side_keep(&target).await?;
        self.store.lock().await.side_receipt(person, request).await
    }
}

#[cfg(test)]
#[path = "side_lifecycle_test.rs"]
mod tests;
