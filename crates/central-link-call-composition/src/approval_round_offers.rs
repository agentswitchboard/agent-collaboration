//! How a delivery offers committed live items and single recovery items on a socket.
use crate::{
    OrganizationApprovalTransactions,
    approval_delivery::{ApprovalDelivery, ApprovalMacCallSkip},
    approval_round::{ApprovalTry, Offer, SocketApprovalRounds},
};
use fleet_approvals::{CommittedApprovalEffects, CommittedApprovalNotice};
use fleet_lent_transaction::CentralTransaction;
use fleet_rpc::CallFailure;
use futures_util::stream::{self, StreamExt};
use sqlx_core::{
    arguments::IntoArguments, column::ColumnIndex, database::Database, decode::Decode,
    encode::Encode, types::Type,
};
use std::sync::Arc;

pub(crate) const OPEN_OFFERS: usize = 8;

/// Outcome of offering one item on a socket.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OfferOutcome {
    Done,
    NotNeeded,
    Retry,
    LedgerFull,
}

impl<Transactions, Db> ApprovalDelivery<Transactions>
where
    Transactions: OrganizationApprovalTransactions,
    for<'connection> Transactions::Transaction<'connection>: CentralTransaction<Database = Db>,
    Db: Database,
    Db::Arguments: IntoArguments<Db>,
    String: Type<Db> + for<'query> Encode<'query, Db> + for<'row> Decode<'row, Db>,
    Option<String>: Type<Db> + for<'query> Encode<'query, Db> + for<'row> Decode<'row, Db>,
    Option<i64>: Type<Db> + for<'row> Decode<'row, Db>,
    i64: Type<Db> + for<'query> Encode<'query, Db> + for<'row> Decode<'row, Db>,
    for<'row> &'row str: ColumnIndex<Db::Row>,
{
    pub(crate) fn offer_all(
        &self,
        offers: CommittedApprovalEffects,
    ) -> collaboration_central_core::LinkCallCompletion {
        let delivery = self.clone();
        Box::pin(async move {
            delivery.offer_live(offers).await;
        })
    }

    async fn offer_live(&self, offers: CommittedApprovalEffects) {
        self.reclaim_settled(offers.settled_mac_calls).await;
        let mut live_items: Vec<(Arc<SocketApprovalRounds>, Offer)> = Vec::new();
        let items = offers
            .endings
            .into_iter()
            .map(Offer::Ending)
            .chain(offers.notices.into_iter().map(Offer::Notice));
        for item in items {
            #[cfg(feature = "test-support")]
            self.transport
                .fixture_mac_delivery_event(item.before())
                .await;
            let socket = self
                .transport
                .rounds_for(&item.address(), Some(&item.key()));
            let Some(socket) = socket.filter(|owner| !owner.is_active(&item.key())) else {
                #[cfg(feature = "test-support")]
                self.transport
                    .fixture_mac_delivery_event(item.after())
                    .await;
                continue;
            };
            live_items.push((socket, item));
        }
        stream::iter(live_items)
            .for_each_concurrent(None, |(socket, offer)| async move {
                let key = offer.key();
                let _claim = socket.begin_live(key);
                let outcome = self
                    .offer_single_item(&socket, &offer, ApprovalTry::New)
                    .await;
                #[cfg(feature = "test-support")]
                self.transport
                    .fixture_mac_delivery_event(offer.after())
                    .await;
                if outcome == OfferOutcome::Retry {
                    self.transport.wait_for_retry().await;
                    #[cfg(feature = "test-support")]
                    self.transport
                        .fixture_mac_delivery_event(offer.before())
                        .await;
                    let _ = self
                        .offer_single_item(&socket, &offer, ApprovalTry::Second)
                        .await;
                    #[cfg(feature = "test-support")]
                    self.transport
                        .fixture_mac_delivery_event(offer.after())
                        .await;
                }
            })
            .await;
        for lease in offers.leases {
            self.schedule_lease(lease);
        }
    }

    // Delivery lives with the socket. Registration reconstructs the work from
    // pending_arm after replacement, and a repeated announcement shares the claim.
    pub(crate) fn schedule_lease(&self, lease: fleet_approvals::ApprovalLeaseDelivery) {
        use central_link_protocol::{MacCall, MacCallAddress};
        use fleet_approvals::ApprovalLeaseDelivery;
        let scope = match &lease {
            ApprovalLeaseDelivery::Activate(scope, _) => Some(scope.clone()),
            ApprovalLeaseDelivery::Clear(..) => None,
        };
        let mut call = crate::approval_delivery::lease_call(lease);
        let address = MacCallAddress::from(&call);
        let (Some(scope), MacCall::ActivateApprovalLease(envelope)) = (scope, &call) else {
            if let MacCall::ClearApprovalLease(clear) = &call
                && let Some(socket) = self.transport.rounds_for(&address, None)
            {
                socket.settle_activation((
                    clear.body.approval_grant_lease_id.clone(),
                    clear.body.router_run.clone(),
                ));
            }
            self.transport
                .schedule_lease(&address, self.transport.send_lease(call));
            return;
        };
        let Some(socket) = self.transport.rounds_for(&address, None) else {
            tracing::warn!("lease pending until Router registration");
            return;
        };
        let id = envelope.body.approval_grant_lease_id.clone();
        let Some((claim, cancelled)) =
            socket.claim_activation((id.clone(), scope.run.router_run.clone()))
        else {
            return;
        };
        let delivery = self.clone();
        let retry = async move {
            let mut delay = std::time::Duration::from_secs(5);
            let mut failures = 0_u64;
            loop {
                let send = delivery.transport.send_lease(call.clone());
                let wait = delivery.transport.wait_for_activation_retry(delay);
                futures_util::future::join(send, wait).await;
                failures = failures.saturating_add(1);
                delay = (delay * 2).min(std::time::Duration::from_secs(60));
                loop {
                    let target = scope.clone();
                    let lease = id.clone();
                    let clock = delivery.application.clock.clone();
                    let check = delivery.application.transactions.apply_approval(
                        scope.organization_id.clone(),crate::ApprovalAlarmPublication::WithCommit,
                        move |loan| Box::pin(async move {
                            use fleet_runtime_ports::Clock;
                            let sampled = fleet_approvals::ApprovalApplyingTime::read(loan,clock.now()).await?.now();
                            let now = central_engine_model::EngineTime::from_timestamp_millis(sampled.unix_millis())
                                .ok_or(central_storage::StoreFailure::Unavailable)?;
                            let deadline = crate::approval_dispatch::ApprovalStore::pending_activation_deadline(loan,&target,&lease,now).await?;
                            Ok(deadline.map(|at| (at,now)))
                        })).await;
                    match check {
                        Ok(applied) => {
                            let Some((at, now)) = applied.output else {
                                return;
                            };
                            let MacCall::ActivateApprovalLease(activation) = &mut call else {
                                return;
                            };
                            let Ok(remaining) =
                                u64::try_from(at.timestamp_millis() - now.timestamp_millis())
                            else {
                                return;
                            };
                            activation.body.remaining_ms =
                                remaining.min(activation.body.remaining_ms);
                            if failures == 3 || (failures > 3 && failures.is_power_of_two()) {
                                tracing::error!(%id, failures, "approval lease still awaiting acknowledgement");
                            }
                            break;
                        }
                        Err(error) => {
                            tracing::warn!(?error, %id, "could not recheck pending activation");
                            delivery.transport.wait_for_activation_retry(delay).await;
                            delay = (delay * 2).min(std::time::Duration::from_secs(60));
                        }
                    }
                }
            }
        };
        self.transport.schedule_lease(
            &address,
            Box::pin(async move {
                let _claim = claim;
                let _ = futures_util::future::Abortable::new(retry, cancelled).await;
            }),
        );
    }

    pub(crate) async fn offer_single_item(
        &self,
        socket: &Arc<SocketApprovalRounds>,
        offer: &Offer,
        attempt: ApprovalTry,
    ) -> OfferOutcome {
        let _permit = if matches!(offer, Offer::Notice(_)) {
            Some(socket.notice_place().await)
        } else {
            None
        };
        let current = self.transport.rounds_for(&offer.address(), None);
        if !current
            .as_ref()
            .is_some_and(|active| Arc::ptr_eq(active, socket))
        {
            return OfferOutcome::NotNeeded;
        }
        match offer {
            Offer::Ending(ending) => self.offer_one(ending.clone(), attempt).await,
            Offer::Notice(notice) => self.offer_one_notice(notice.clone(), attempt).await,
        }
    }

    async fn offer_one_notice(
        &self,
        notice: CommittedApprovalNotice,
        attempt: ApprovalTry,
    ) -> OfferOutcome {
        let (_, _, id) = notice.clone().into_destination();
        match self.transport.offer_notice(notice, attempt).await {
            Err(failure) => {
                let retry = failure == CallFailure::NeverReached;
                let (stage, cause) = match failure {
                    CallFailure::NeverReached | CallFailure::VocabularyTooOld => (
                        fleet_contracts::ApprovalOfferStage::Write,
                        fleet_contracts::ApprovalOfferMissCause::NeverReached,
                    ),
                    CallFailure::AnswerLost => (
                        fleet_contracts::ApprovalOfferStage::Reply,
                        fleet_contracts::ApprovalOfferMissCause::AnswerLost,
                    ),
                };
                self.transport.observe(attempt.missed_observation(
                    id,
                    fleet_contracts::ApprovalOfferKind::Notice,
                    stage,
                    cause,
                    retry,
                ));
                if retry {
                    OfferOutcome::Retry
                } else {
                    OfferOutcome::Done
                }
            }
            Ok(crate::ApprovalMacCall::Skipped(ApprovalMacCallSkip::LedgerFull)) => {
                OfferOutcome::LedgerFull
            }
            Ok(crate::ApprovalMacCall::Skipped(ApprovalMacCallSkip::NotNeeded)) => {
                OfferOutcome::NotNeeded
            }
            Ok(crate::ApprovalMacCall::Settled) => OfferOutcome::Done,
            Ok(crate::ApprovalMacCall::Attempted(Ok(
                central_link_protocol::approval_rpc::ApprovalNoticeReply::NotHere {},
            ))) => {
                self.transport.observe(attempt.missed_observation(
                    id,
                    fleet_contracts::ApprovalOfferKind::Notice,
                    fleet_contracts::ApprovalOfferStage::Reply,
                    fleet_contracts::ApprovalOfferMissCause::NotHere,
                    false,
                ));
                OfferOutcome::Done
            }
            Ok(crate::ApprovalMacCall::Attempted(Ok(
                central_link_protocol::approval_rpc::ApprovalNoticeReply::Received {},
            ))) => OfferOutcome::Done,
            Ok(crate::ApprovalMacCall::Attempted(Err(reason))) => {
                self.transport.observe(attempt.missed_observation(
                    id,
                    fleet_contracts::ApprovalOfferKind::Notice,
                    fleet_contracts::ApprovalOfferStage::Reply,
                    crate::approval_round::refusal_miss_cause(reason),
                    false,
                ));
                OfferOutcome::Done
            }
        }
    }
}
