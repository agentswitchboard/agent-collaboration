//! How a delivery offers one round on a socket: first tries, then the second ones.
use crate::{
    OrganizationApprovalTransactions,
    approval_delivery::{ApprovalDelivery, ApprovalMacCallSkip},
    approval_round::{ApprovalTry, Offer, Round, SocketApprovalRounds},
};
use fleet_approvals::CommittedApprovalEffects;
use fleet_lent_transaction::CentralTransaction;
use fleet_rpc::CallFailure;
use futures_util::stream::{self, StreamExt};
use sqlx_core::{
    arguments::IntoArguments, column::ColumnIndex, database::Database, decode::Decode,
    encode::Encode, types::Type,
};
use std::sync::Arc;

const OPEN_OFFERS: usize = 8;

/// Outcome of offering one item in a round.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OfferOutcome {
    Done,
    Retry,
    LedgerFull,
}

/// Whether a recovery page completed normally or met a full Mac-call ledger.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BatchProgress {
    Completed,
    LedgerFull,
}

impl BatchProgress {
    fn combine(self, other: Self) -> Self {
        match (self, other) {
            (Self::LedgerFull, _) | (_, Self::LedgerFull) => Self::LedgerFull,
            (Self::Completed, Self::Completed) => Self::Completed,
        }
    }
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
            let _ = delivery.offer_rounds(offers, ApprovalTry::New).await;
        })
    }

    pub(crate) async fn offer_rounds(
        &self,
        offers: CommittedApprovalEffects,
        attempt: ApprovalTry,
    ) -> BatchProgress {
        self.reclaim_settled(offers.settled_mac_calls).await;
        let mut batches: Vec<(Arc<SocketApprovalRounds>, Round)> = Vec::new();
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
            let Some(socket) =
                socket.filter(|owner| attempt != ApprovalTry::New || !owner.is_active(&item.key()))
            else {
                #[cfg(feature = "test-support")]
                self.transport
                    .fixture_mac_delivery_event(item.after())
                    .await;
                continue;
            };
            if attempt == ApprovalTry::New {
                batches.push((socket, Round::from_single(item, attempt)));
            } else if let Some((_, batch)) = batches
                .iter_mut()
                .find(|(other, _)| Arc::ptr_eq(other, &socket))
            {
                batch.push(item, attempt);
            } else {
                batches.push((socket, Round::from_single(item, attempt)));
            }
        }

        if attempt == ApprovalTry::New {
            stream::iter(batches)
                .for_each_concurrent(None, |(socket, batch)| async move {
                    let Some((offer, _)) = batch.first() else {
                        return;
                    };
                    let key = offer.key();
                    let _claim = socket.begin_live(key);
                    let (retry, delay, _) = self.offer_batch(&socket, batch).await;
                    if let Some(delay) = delay {
                        delay.await;
                        let _ = self.offer_batch(&socket, retry).await;
                    }
                })
                .await;
            return BatchProgress::Completed;
        }

        let mut progress = BatchProgress::Completed;
        for (socket, batch) in batches {
            let Some(_owner) = socket.begin_round(&batch) else {
                continue;
            };
            let (retry, delay, batch_progress) = self.offer_batch(&socket, batch).await;
            progress = progress.combine(batch_progress);
            let socket_still_live = retry.first().is_some_and(|(offer, _)| {
                self.transport
                    .rounds_for(&offer.address(), None)
                    .is_some_and(|active| Arc::ptr_eq(&active, &socket))
            });
            if let Some(delay) = delay.filter(|_| socket_still_live) {
                delay.await;
                let (_, _, retry_progress) = self.offer_batch(&socket, retry).await;
                progress = progress.combine(retry_progress);
            }
        }
        progress
    }

    async fn offer_batch(
        &self,
        socket: &Arc<SocketApprovalRounds>,
        batch: Round,
    ) -> (
        Round,
        Option<collaboration_central_core::LinkCallCompletion>,
        BatchProgress,
    ) {
        let mut attempts = stream::iter(batch.into_sorted_items())
            .map(|(offer, attempt)| async move {
                #[cfg(feature = "test-support")]
                if attempt == ApprovalTry::Second {
                    self.transport
                        .fixture_mac_delivery_event(offer.before())
                        .await;
                }
                let _permit = if matches!(&offer, Offer::Notice(_)) {
                    Some(socket.notice_place().await)
                } else {
                    None
                };
                let current = self.transport.rounds_for(&offer.address(), None);
                let outcome = if current
                    .as_ref()
                    .is_some_and(|active| Arc::ptr_eq(active, socket))
                {
                    match &offer {
                        Offer::Ending(ending) => self.offer_one(ending.clone(), attempt).await,
                        Offer::Notice(notice) => {
                            let (_, _, id) = notice.clone().into_destination();
                            match self.transport.offer_notice(notice.clone(), attempt).await {
                                Err(failure) => {
                                    let retry = failure == CallFailure::NeverReached;
                                    let (stage, cause) = match failure {
                                        CallFailure::NeverReached => (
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
                                Ok(crate::ApprovalMacCall::Skipped(
                                    ApprovalMacCallSkip::LedgerFull,
                                )) => OfferOutcome::LedgerFull,
                                Ok(
                                    crate::ApprovalMacCall::Skipped(ApprovalMacCallSkip::NotNeeded)
                                    | crate::ApprovalMacCall::Settled,
                                ) => OfferOutcome::Done,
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
                } else {
                    OfferOutcome::Done
                };
                let delay = (outcome == OfferOutcome::Retry && attempt != ApprovalTry::Second)
                    .then(|| self.transport.wait_for_retry());
                #[cfg(feature = "test-support")]
                self.transport
                    .fixture_mac_delivery_event(offer.after())
                    .await;
                (outcome, delay.map(|delay| (offer, delay)))
            })
            .buffer_unordered(OPEN_OFFERS);
        let mut retry = Round::default();
        let mut latest = None;
        let mut progress = BatchProgress::Completed;
        while let Some((outcome, maybe_retry)) = attempts.next().await {
            if outcome == OfferOutcome::LedgerFull {
                progress = BatchProgress::LedgerFull;
            }
            if let Some((item, delay)) = maybe_retry {
                latest = Some(delay);
                retry.push(item, ApprovalTry::Second);
            }
        }
        (retry, latest, progress)
    }
}
