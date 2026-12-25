//! One physical socket drains its first offers before spending any second tries.
#[cfg(feature = "test-support")]
use crate::FixtureMacDeliveryEvent;
use crate::{OrganizationApprovalTransactions, approval_delivery::ApprovalDelivery};
use central_link_protocol::{
    MacCallAddress, MacCallDeliveryKey, MacCallSkip, SocketMacCallState,
    approval_rpc::{ApprovalHolderTarget, ApprovalNoticeTarget},
};
use fleet_approvals::{CommittedApprovalEffects, CommittedApprovalNotice, CommittedApprovalOffer};
use fleet_lent_transaction::CentralTransaction;
use fleet_rpc::CallFailure;
use futures_util::stream::{self, StreamExt};
use sqlx_core::{
    arguments::IntoArguments, column::ColumnIndex, database::Database, decode::Decode,
    encode::Encode, types::Type,
};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

#[path = "approval_notice_slots.rs"]
mod approval_notice_slots;
const OPEN_OFFERS: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApprovalTry {
    New,
    Recovery,
    Second,
}

impl ApprovalTry {
    pub(crate) fn missed(
        self,
        request_id: &workspace_ids::ApprovalRequestId,
        kind: &str,
        stage: &str,
        cause: impl std::fmt::Debug,
        retry: bool,
    ) {
        let try_number = if self == Self::Second { 2 } else { 1 };
        tracing::warn!(%request_id, kind, stage, ?cause, try_number, "approval offer missed");
        if !retry || self == Self::Second {
            tracing::warn!(%request_id, kind, "approval remains owed until renewal, registration or reconnect");
        }
    }

    pub fn claim(
        self,
        ledger: &mut SocketMacCallState,
        key: MacCallDeliveryKey,
    ) -> Result<(), MacCallSkip> {
        match self {
            Self::New => ledger.begin(key),
            Self::Recovery | Self::Second => ledger.begin_recovery(key),
        }
    }
}

enum Offer {
    Ending(CommittedApprovalOffer),
    Notice(CommittedApprovalNotice),
}

impl Offer {
    #[cfg(feature = "test-support")]
    fn before(&self) -> FixtureMacDeliveryEvent {
        match self {
            Self::Ending(_) => FixtureMacDeliveryEvent::BeforeMacEndingOffer,
            Self::Notice(_) => FixtureMacDeliveryEvent::BeforeMacNoticeOffer,
        }
    }

    #[cfg(feature = "test-support")]
    fn after(&self) -> FixtureMacDeliveryEvent {
        match self {
            Self::Ending(_) => FixtureMacDeliveryEvent::AfterMacEndingOffer,
            Self::Notice(_) => FixtureMacDeliveryEvent::AfterMacNoticeOffer,
        }
    }

    fn address(&self) -> MacCallAddress {
        match self {
            Self::Ending(ending) => {
                let holder = ending.holder_address();
                MacCallAddress::DeliverEnding(ApprovalHolderTarget {
                    organization_id: holder.organization_id.clone(),
                    machine_id: holder.run.enrollment.machine_id.clone(),
                    enrollment_id: holder.run.enrollment.enrollment_id.clone(),
                    router_run: holder.run.router_run.clone(),
                })
            }
            Self::Notice(notice) => {
                let (organization_id, destination, _) = notice.clone().into_destination();
                MacCallAddress::ApprovalNotice(ApprovalNoticeTarget {
                    organization_id,
                    machine_id: destination.enrollment.machine_id,
                    enrollment_id: destination.enrollment.enrollment_id,
                    session_id: destination.session_id,
                })
            }
        }
    }

    fn key(&self) -> MacCallDeliveryKey {
        match self {
            Self::Ending(ending) => MacCallDeliveryKey::Ending(
                ending.request_id().clone(),
                ending.holder_address().run.router_run.clone(),
            ),
            Self::Notice(notice) => {
                let (_, destination, request) = notice.clone().into_destination();
                MacCallDeliveryKey::Notice(request, destination.session_id)
            }
        }
    }
}

#[derive(Default)]
struct Round(Vec<(Offer, ApprovalTry)>);

impl Round {
    fn merge(&mut self, other: Self) {
        for (offer, attempt) in other.0 {
            let key = offer.key();
            if let Some((_, pending)) = self.0.iter_mut().find(|(item, _)| item.key() == key) {
                if attempt == ApprovalTry::Recovery {
                    *pending = attempt;
                }
            } else {
                self.0.push((offer, attempt));
            }
        }
    }
}

/// None is idle. While owned, concurrent submissions share the one following round.
#[derive(Default)]
pub struct SocketApprovalRounds {
    state: Mutex<SocketActivity>,
    notices: approval_notice_slots::NoticeSlots,
}

#[derive(Default)]
struct SocketActivity {
    live: Vec<MacCallDeliveryKey>,
    recovery: Option<ActiveRound>,
    renewal: Option<PendingRenewal>,
}

struct PendingRenewal {
    prior: Vec<MacCallDeliveryKey>,
    wake: Box<dyn FnOnce() + Send>,
}

impl SocketActivity {
    fn wake_if_idle(&mut self) -> Option<Box<dyn FnOnce() + Send>> {
        if self.recovery.is_none() && self.renewal.as_ref()?.prior.is_empty() {
            self.renewal.take().map(|renewal| renewal.wake)
        } else {
            None
        }
    }
}

struct LiveOffer(Arc<SocketApprovalRounds>, MacCallDeliveryKey);

impl Drop for LiveOffer {
    fn drop(&mut self) {
        let mut pending = self.0.pending();
        pending.live.retain(|key| key != &self.1);
        if let Some(renewal) = &mut pending.renewal {
            renewal.prior.retain(|key| key != &self.1);
        }
        let wake = pending.wake_if_idle();
        drop(pending);
        if let Some(wake) = wake {
            wake();
        }
    }
}

struct ActiveRound {
    keys: Vec<MacCallDeliveryKey>,
    following: Round,
}

impl ActiveRound {
    fn started(round: &Round) -> Self {
        Self {
            keys: round.0.iter().map(|(item, _)| item.key()).collect(),
            following: Round::default(),
        }
    }
}

impl SocketApprovalRounds {
    fn pending(&self) -> MutexGuard<'_, SocketActivity> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Replacing the previous wake coalesces renewals. The surviving check
    /// takes a fresh ledger snapshot only after the offers have finished.
    pub fn defer_renewal(&self, wake: impl FnOnce() + Send + 'static) -> bool {
        let mut pending = self.pending();
        if pending.recovery.is_none() && pending.live.is_empty() {
            return false;
        }
        // New traffic after this event must not keep postponing the read.
        pending.renewal = Some(PendingRenewal {
            prior: pending.live.clone(),
            wake: Box::new(wake),
        });
        true
    }

    pub fn is_active(&self, key: &MacCallDeliveryKey) -> bool {
        let state = self.pending();
        state.live.contains(key)
            || state
                .recovery
                .as_ref()
                .is_some_and(|active| active.keys.contains(key))
    }

    fn submit(self: &Arc<Self>, round: Round) -> Option<(RoundOwner, Round)> {
        let mut pending = self.pending();
        if let Some(next) = pending.recovery.as_mut() {
            next.following.merge(round);
            return None;
        }
        pending.recovery = Some(ActiveRound::started(&round));
        Some((RoundOwner(Some(self.clone())), round))
    }
}

struct RoundOwner(Option<Arc<SocketApprovalRounds>>);

impl RoundOwner {
    fn next(&mut self) -> Option<Round> {
        let owner = self.0.take()?;
        let mut pending = owner.pending();
        let active = pending.recovery.take()?;
        let next = active.following;
        if next.0.is_empty() {
            let wake = pending.wake_if_idle();
            drop(pending);
            if let Some(wake) = wake {
                wake();
            }
            return None;
        }
        pending.recovery = Some(ActiveRound::started(&next));
        drop(pending);
        self.0 = Some(owner);
        Some(next)
    }
}

impl Drop for RoundOwner {
    fn drop(&mut self) {
        if let Some(owner) = self.0.take() {
            let mut state = owner.pending();
            state.recovery = None;
            let wake = state.wake_if_idle();
            drop(state);
            if let Some(wake) = wake {
                wake();
            }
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
        Box::pin(async move { delivery.offer_rounds(offers, ApprovalTry::New).await })
    }

    pub(crate) async fn offer_rounds(
        &self,
        offers: CommittedApprovalEffects,
        attempt: ApprovalTry,
    ) {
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
                batches.push((socket, Round(vec![(item, attempt)])));
            } else if let Some((_, batch)) = batches
                .iter_mut()
                .find(|(other, _)| Arc::ptr_eq(other, &socket))
            {
                batch.0.push((item, attempt));
            } else {
                batches.push((socket, Round(vec![(item, attempt)])));
            }
        }

        stream::iter(batches)
            .for_each_concurrent(None, |(socket, batch)| async move {
                if attempt == ApprovalTry::New {
                    let Some((offer, _)) = batch.0.first() else {
                        return;
                    };
                    let key = offer.key();
                    socket.pending().live.push(key.clone());
                    let _claim = LiveOffer(socket.clone(), key);
                    let (retry, delay) = self.offer_batch(&socket, batch).await;
                    if let Some(delay) = delay {
                        delay.await;
                        self.offer_batch(&socket, retry).await;
                    }
                    return;
                }
                let Some((mut owner, mut batch)) = socket.submit(batch) else {
                    return;
                };
                loop {
                    let (retry, delay) = self.offer_batch(&socket, batch).await;
                    if let Some(delay) = delay {
                        delay.await;
                        self.offer_batch(&socket, retry).await;
                    }
                    let Some(next) = owner.next() else { return };
                    batch = next;
                }
            })
            .await;
    }

    async fn offer_batch(
        &self,
        socket: &Arc<SocketApprovalRounds>,
        mut batch: Round,
    ) -> (
        Round,
        Option<collaboration_central_core::LinkCallCompletion>,
    ) {
        batch
            .0
            .sort_by_key(|(offer, _)| matches!(offer, Offer::Notice(_)));
        let mut attempts = stream::iter(batch.0)
            .map(|(offer, attempt)| async move {
                #[cfg(feature = "test-support")]
                if attempt == ApprovalTry::Second {
                    self.transport
                        .fixture_mac_delivery_event(offer.before())
                        .await;
                }
                let _permit = if matches!(&offer, Offer::Notice(_)) {
                    Some(socket.notices.acquire().await)
                } else { None };
                let current = self.transport.rounds_for(&offer.address(), None);
                let retry = if current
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
                                    attempt.missed(&id, "notice", if retry { "write" } else { "reply" }, failure, retry);
                                    retry
                                }
                                Ok(crate::ApprovalMacCall::Attempted(Ok(central_link_protocol::approval_rpc::ApprovalNoticeReply::NotHere {}))) => {
                                    attempt.missed(&id, "notice", "reply", "NotHere", false);
                                    false
                                }
                                Ok(crate::ApprovalMacCall::Attempted(Err(reason))) => {
                                    attempt.missed(&id, "notice", "reply", reason, false);
                                    false
                                }
                                Ok(_) => false,
                            }
                        },
                    }
                } else {
                    false
                };
                let delay = (retry && attempt != ApprovalTry::Second)
                    .then(|| self.transport.wait_for_retry());
                #[cfg(feature = "test-support")]
                self.transport
                    .fixture_mac_delivery_event(offer.after())
                    .await;
                delay.map(|delay| (offer, delay))
            })
            .buffer_unordered(OPEN_OFFERS);
        let mut retry = Round::default();
        let mut latest = None;
        while let Some(result) = attempts.next().await {
            if let Some((item, delay)) = result {
                latest = Some(delay);
                retry.0.push((item, ApprovalTry::Second));
            }
        }
        (retry, latest)
    }
}
