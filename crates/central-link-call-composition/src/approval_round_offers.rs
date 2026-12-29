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
        stream::iter(offers.leases)
            .for_each_concurrent(8, |lease| {
                self.transport
                    .send_lease(crate::approval_delivery::lease_call(lease))
            })
            .await;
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
