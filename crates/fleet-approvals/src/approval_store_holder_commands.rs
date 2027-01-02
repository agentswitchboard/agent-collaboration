use approval_request_protocol::{
    DeliverEndingReply, DeliverEndingRequest, ErasedApprovalMarker, Raise, RaiseReply, RunRefusal,
    StopReply, StopRequest,
};
use fleet_runtime_ports::workspace_decode_error::corrupt;
use workspace_ids::{ApprovalRequestId, WorkspaceId};

use super::{ApprovalApplyFailure, ApprovalApplyingStore, ApprovalTransitionOutput};
use crate::{
    ApprovalEvent, ApprovalReceipt, ApprovalRefusal, ApprovalReplyAddress, ApprovalRequestKey,
    ApprovalRouting, ApprovalSession, ApprovalSessionFacts, ApprovalState, PendingApprovalReply,
    ProviderSessionAvailability, RaiseAdmission,
    approval_lifecycle_admission::stop_binding,
    approval_retention::read_erased_approval,
    approval_store_reads::{
        SETTLEMENT_PAGE_SIZE, ScopedHolderRequest, read_holder_request,
        read_recoverable_approval_rows,
    },
    approval_store_scope::{ApprovalHolderAdmission, ApprovalHolderScope, ApprovalRequestRowId},
    approval_store_transaction::ApprovalStoreTransaction,
};

/// Opaque row cursor for paging owed approval ending recovery across transactions.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ApprovalEndingCursor(ApprovalRequestRowId);

#[derive(Debug)]
pub enum ApprovalHolderCommand {
    Raise(Box<Raise>),
    Stop(StopRequest),
    DeliveryReply {
        request: Box<DeliverEndingRequest>,
        reply: DeliverEndingReply,
    },
    Reoffer {
        request_id: ApprovalRequestId,
    },
}

#[derive(Debug, Eq, PartialEq)]
pub enum ApprovalHolderReply {
    Raised(RaiseReply),
    Stopped(StopReply),
    NoReply,
}

impl ApprovalHolderCommand {
    fn approval_request_id(&self) -> &ApprovalRequestId {
        match self {
            Self::Raise(raise) => raise.request_id(),
            Self::Stop(stop) => stop_binding(stop).0,
            Self::DeliveryReply { request, .. } => request.request_id(),
            Self::Reoffer { request_id } => request_id,
        }
    }

    fn holder_binding_matches(&self, scope: &ApprovalHolderScope) -> bool {
        match self {
            Self::Raise(raise) => raise.router_run() == &scope.run.router_run,
            Self::Stop(stop) => stop_binding(stop).1 == &scope.run.router_run,
            Self::DeliveryReply { .. } | Self::Reoffer { .. } => true,
        }
    }

    fn authority_refused(&self, refusal: RunRefusal) -> ApprovalHolderReply {
        match self {
            Self::Raise(_) => ApprovalHolderReply::Raised(RaiseReply::AuthorityRefused { refusal }),
            Self::Stop(_) => ApprovalHolderReply::Stopped(StopReply::AuthorityRefused { refusal }),
            Self::DeliveryReply { .. } | Self::Reoffer { .. } => ApprovalHolderReply::NoReply,
        }
    }

    fn erased_request(&self, marker: ErasedApprovalMarker) -> ApprovalHolderReply {
        match self {
            Self::Raise(_) => ApprovalHolderReply::Raised(RaiseReply::AlreadyEnded { marker }),
            Self::Stop(_) => ApprovalHolderReply::Stopped(StopReply::Stands {
                ending: marker.ending,
            }),
            Self::DeliveryReply { .. } | Self::Reoffer { .. } => ApprovalHolderReply::NoReply,
        }
    }

    fn request_belongs_to_other_holder(&self) -> ApprovalHolderReply {
        match self {
            Self::Raise(_) => ApprovalHolderReply::Raised(RaiseReply::ContentsDiffer {}),
            Self::Stop(_) => ApprovalHolderReply::Stopped(StopReply::NotVisible {}),
            Self::DeliveryReply { .. } | Self::Reoffer { .. } => ApprovalHolderReply::NoReply,
        }
    }
}

impl<Transaction, Sessions> ApprovalApplyingStore<'_, Transaction, Sessions>
where
    Transaction: ApprovalStoreTransaction,
    Sessions: ApprovalSessionFacts<Transaction>,
{
    /// Apply a request from an authenticated holder. The Raise body carries no route.
    pub async fn apply_holder_command(
        &mut self,
        holder: &ApprovalHolderAdmission,
        command: ApprovalHolderCommand,
    ) -> Result<PendingApprovalReply<ApprovalHolderReply>, ApprovalApplyFailure> {
        let applied = self.apply_holder(holder, command).await?;
        Ok(self.stage_reply(
            ApprovalReplyAddress::Holder(holder.holder_scope().clone()),
            applied,
        ))
    }

    /// Stage only a Raise reply. A mismatched receipt rejects the applying loan.
    pub async fn raise_from_holder(
        &mut self,
        holder: &ApprovalHolderAdmission,
        raise: Box<Raise>,
    ) -> Result<PendingApprovalReply<RaiseReply>, ApprovalApplyFailure> {
        let transition = self
            .apply_holder(holder, ApprovalHolderCommand::Raise(raise))
            .await?;
        let ApprovalHolderReply::Raised(ref reply) = transition.reply else {
            return Err(corrupt("approval_store.holder_raise_reply").into());
        };
        let reply = reply.clone();
        Ok(self.stage_reply(
            ApprovalReplyAddress::Holder(holder.holder_scope().clone()),
            transition.replace_reply(reply),
        ))
    }

    /// Stage only a Stop reply. A mismatched receipt rejects the applying loan.
    pub async fn stop_from_holder(
        &mut self,
        holder: &ApprovalHolderAdmission,
        stop: StopRequest,
    ) -> Result<PendingApprovalReply<StopReply>, ApprovalApplyFailure> {
        let transition = self
            .apply_holder(holder, ApprovalHolderCommand::Stop(stop))
            .await?;
        let ApprovalHolderReply::Stopped(ref reply) = transition.reply else {
            return Err(corrupt("approval_store.holder_stop_reply").into());
        };
        let reply = reply.clone();
        Ok(self.stage_reply(
            ApprovalReplyAddress::Holder(holder.holder_scope().clone()),
            transition.replace_reply(reply),
        ))
    }

    /// Stage only successful application of a correlated holder delivery answer.
    pub async fn record_holder_delivery(
        &mut self,
        holder: &ApprovalHolderAdmission,
        request: Box<DeliverEndingRequest>,
        reply: DeliverEndingReply,
    ) -> Result<PendingApprovalReply<()>, ApprovalApplyFailure> {
        let transition = self
            .apply_holder(
                holder,
                ApprovalHolderCommand::DeliveryReply { request, reply },
            )
            .await?;
        match transition.reply {
            ApprovalHolderReply::NoReply => Ok(self.stage_reply(
                ApprovalReplyAddress::Holder(holder.holder_scope().clone()),
                transition.replace_reply(()),
            )),
            ApprovalHolderReply::Raised(_) | ApprovalHolderReply::Stopped(_) => {
                Err(corrupt("approval_store.delivery_reply").into())
            }
        }
    }

    async fn apply_holder(
        &mut self,
        holder: &ApprovalHolderAdmission,
        command: ApprovalHolderCommand,
    ) -> Result<ApprovalTransitionOutput<ApprovalHolderReply>, ApprovalApplyFailure> {
        let scope = holder.holder_scope();
        if let Err(refusal) = self
            .check_holder_fence(scope, command.holder_binding_matches(scope))
            .await?
        {
            return Ok(ApprovalTransitionOutput::with_reply(
                command.authority_refused(refusal),
            ));
        }

        let at = self.sample_applying_time()?;
        let request_id = command.approval_request_id();
        let key = ApprovalRequestKey {
            run: scope.run.clone(),
            request_id: request_id.clone(),
        };
        let record = match read_holder_request(self.transaction, scope, request_id, at).await? {
            ScopedHolderRequest::OtherHolder => {
                return Ok(ApprovalTransitionOutput::with_reply(
                    command.request_belongs_to_other_holder(),
                ));
            }
            ScopedHolderRequest::Unseen => {
                match read_erased_approval(self.transaction, scope, request_id).await? {
                    crate::approval_retention::ErasedApprovalLookup::Missing => None,
                    crate::approval_retention::ErasedApprovalLookup::OtherHolder => {
                        return Ok(ApprovalTransitionOutput::with_reply(
                            command.request_belongs_to_other_holder(),
                        ));
                    }
                    crate::approval_retention::ErasedApprovalLookup::Owned(marker) => {
                        return Ok(ApprovalTransitionOutput::with_reply(
                            command.erased_request(marker),
                        ));
                    }
                }
            }
            ScopedHolderRequest::Retained(record) => Some(record),
            ScopedHolderRequest::PastCutoff(cutoff) => {
                let reply = match &command {
                    ApprovalHolderCommand::Raise(_) | ApprovalHolderCommand::Stop(_) => {
                        command.erased_request(cutoff.marker(self.transaction).await?)
                    }
                    ApprovalHolderCommand::DeliveryReply { .. }
                    | ApprovalHolderCommand::Reoffer { .. } => ApprovalHolderReply::NoReply,
                };
                return Ok(ApprovalTransitionOutput::with_reply(reply));
            }
        };
        let prior = record
            .as_ref()
            .map_or(&ApprovalState::Unraised, |saved| &saved.state);
        let key_for_match = request_id.clone();
        let (event, workspace) = match command {
            ApprovalHolderCommand::Raise(raise) => {
                if record.is_none() && raise.check_new_offer_size().is_err() {
                    return Err(ApprovalApplyFailure::Lifecycle(
                        ApprovalRefusal::InvalidInitialRoute,
                    ));
                }
                let (routing, admission, workspace) = if record.is_none() {
                    self.resolve_first_raise(scope, &raise).await?
                } else {
                    // The reducer replays the frozen row with its original route and
                    // admission; it reads neither for a request already saved.
                    (
                        ApprovalRouting::Owner,
                        RaiseAdmission {
                            provider_session: ProviderSessionAvailability::Live,
                        },
                        None,
                    )
                };
                (
                    ApprovalEvent::Raise {
                        key,
                        raise,
                        routing,
                        admission,
                    },
                    workspace,
                )
            }
            ApprovalHolderCommand::Stop(request) => (ApprovalEvent::Stop { key, request }, None),
            ApprovalHolderCommand::DeliveryReply { request, reply } => (
                ApprovalEvent::DeliveryReply {
                    key,
                    request,
                    reply,
                },
                None,
            ),
            ApprovalHolderCommand::Reoffer { .. } => (ApprovalEvent::Reoffer, None),
        };
        let row_id = record.as_ref().map(|saved| &saved.row_id);
        let first_owner = record.is_none()
            && matches!(
                &event,
                ApprovalEvent::Raise {
                    routing: ApprovalRouting::Owner,
                    ..
                }
            );
        let (mut applied, _) = self
            .apply_request_event_with_workspace(row_id, scope, prior, event, at, workspace.as_ref())
            .await?;
        if first_owner
            && self.capabilities.is_some()
            && let Some(workspace) = workspace.as_ref()
            && matches!(
                applied.reply,
                Some(ApprovalReceipt::Raise(RaiseReply::Receipt { .. }))
            )
            && let ScopedHolderRequest::Retained(fresh) =
                read_holder_request(self.transaction, scope, &key_for_match, at).await?
            && let ApprovalState::Waiting { saved } = &fresh.state
            && let Some(decision) = self
                .match_lease(
                    &fresh.state,
                    workspace,
                    saved.raise.requesting_session(),
                    scope,
                    scope,
                    at,
                )
                .await?
        {
            let ended = self
                .apply_request_event(Some(&fresh.row_id), scope, &fresh.state, decision, at)
                .await?;
            applied.ending_offers.extend(ended.ending_offers);
        }
        let reply = match &applied.reply {
            Some(ApprovalReceipt::Raise(reply)) => ApprovalHolderReply::Raised(reply.clone()),
            Some(ApprovalReceipt::Stop(reply)) => ApprovalHolderReply::Stopped(reply.clone()),
            None => ApprovalHolderReply::NoReply,
            Some(
                ApprovalReceipt::Decide(_) | ApprovalReceipt::Read(_) | ApprovalReceipt::PassOn(_),
            ) => {
                return Err(corrupt("approval_store.holder_reply").into());
            }
        };
        Ok(applied.replace_reply(reply))
    }

    /// A staged live effect may outlive the durable debt it represented.
    pub async fn holder_ending_is_owed(
        &mut self,
        holder: &ApprovalHolderScope,
        request_id: &approval_request_protocol::ApprovalRequestId,
    ) -> Result<bool, central_storage::StoreFailure> {
        let at = self.sample_applying_time()?;
        let record = read_holder_request(self.transaction, holder, request_id, at).await?;
        let ScopedHolderRequest::Retained(record) = record else {
            return Ok(false);
        };
        match &record.state {
            ApprovalState::Ended { closed, .. } => {
                Ok(closed.delivery == (approval_request_protocol::Delivery::Owed {}))
            }
            ApprovalState::Unraised
            | ApprovalState::StoppedBeforeRaise { .. }
            | ApprovalState::Waiting { .. } => Ok(false),
        }
    }

    /// Recover one page of current Owed endings for the exact admitted run after `after`.
    pub async fn recover_owed_approval_endings(
        &mut self,
        holder: &ApprovalHolderAdmission,
        after: Option<&ApprovalEndingCursor>,
    ) -> Result<
        PendingApprovalReply<Result<Option<ApprovalEndingCursor>, RunRefusal>>,
        ApprovalApplyFailure,
    > {
        let applied = self.read_owed_endings(holder, after).await?;
        Ok(self.stage_reply(
            ApprovalReplyAddress::Holder(holder.holder_scope().clone()),
            applied,
        ))
    }

    async fn read_owed_endings(
        &mut self,
        holder: &ApprovalHolderAdmission,
        after: Option<&ApprovalEndingCursor>,
    ) -> Result<
        ApprovalTransitionOutput<Result<Option<ApprovalEndingCursor>, RunRefusal>>,
        ApprovalApplyFailure,
    > {
        let scope = holder.holder_scope();
        if let Err(refusal) = self.check_holder_fence(scope, true).await? {
            return Ok(ApprovalTransitionOutput::with_reply(Err(refusal)));
        }
        let at = self.sample_applying_time()?;
        let records = read_recoverable_approval_rows(
            self.transaction,
            scope,
            after.map(|cursor| &cursor.0),
            at,
        )
        .await?;
        let page_full = records.len() == SETTLEMENT_PAGE_SIZE;
        let mut last_row_id = after.map(|cursor| cursor.0.clone());
        let mut ending_offers = Vec::new();
        for record in records {
            if record.scope != *scope {
                return Err(corrupt("approval_requests.recover_holder").into());
            }
            if last_row_id
                .as_ref()
                .is_some_and(|prev| record.row_id.as_str() <= prev.as_str())
            {
                return Err(corrupt("approval_requests.recover_order").into());
            }
            last_row_id = Some(record.row_id.clone());
            let due_or_owed = match &record.state {
                ApprovalState::Waiting { saved } => at >= saved.window.deadline(),
                ApprovalState::Ended { closed, .. } => {
                    closed.delivery == (approval_request_protocol::Delivery::Owed {})
                }
                ApprovalState::Unraised | ApprovalState::StoppedBeforeRaise { .. } => false,
            };
            if due_or_owed {
                let recovered = self
                    .apply_request_event(
                        Some(&record.row_id),
                        scope,
                        &record.state,
                        ApprovalEvent::Reoffer,
                        at,
                    )
                    .await?;
                ending_offers.extend(recovered.ending_offers);
            }
        }
        let next = page_full
            .then_some(last_row_id)
            .flatten()
            .map(ApprovalEndingCursor);
        Ok(ApprovalTransitionOutput {
            reply: Ok(next),
            ending_offers,
        })
    }

    async fn resolve_first_raise(
        &mut self,
        scope: &ApprovalHolderScope,
        raise: &Raise,
    ) -> Result<(ApprovalRouting, RaiseAdmission, Option<WorkspaceId>), ApprovalApplyFailure> {
        // Every request comes from a live provider session, whose workspace
        // becomes the request's authoritative provenance (`initiative/D120`).
        let requester = ApprovalSession {
            enrollment: scope.run.enrollment.clone(),
            session_id: raise.requesting_session().clone(),
        };
        let route = self
            .sessions
            .session_initial_route(self.transaction, &requester)
            .await?;
        let Some(routing) = route else {
            return Ok(unavailable_requester());
        };
        let Some(workspace) = self
            .sessions
            .live_session_workspace(self.transaction, &requester)
            .await?
        else {
            return Ok(unavailable_requester());
        };
        if let ApprovalRouting::Delegate { admitted_parent } = &routing
            && admitted_parent.session_id == requester.session_id
        {
            return Err(ApprovalApplyFailure::Lifecycle(
                ApprovalRefusal::InvalidInitialRoute,
            ));
        }
        Ok((
            routing,
            RaiseAdmission {
                provider_session: ProviderSessionAvailability::Live,
            },
            Some(workspace),
        ))
    }
}

fn unavailable_requester() -> (ApprovalRouting, RaiseAdmission, Option<WorkspaceId>) {
    (
        ApprovalRouting::Owner,
        RaiseAdmission {
            provider_session: ProviderSessionAvailability::NotAvailable,
        },
        None,
    )
}
