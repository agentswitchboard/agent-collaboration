//! Which provider sessions have a running title lane (`sessions/DEL-22`,
//! R57), so a lane can be retired when its registration ends, and who is
//! waiting for Central to settle a title a lane was offered
//! (`session-stream/DEL-15`, R75).
//!
//! A lane runs only while it has a title to send: once Central has settled
//! the newest title it was given, it leaves the table and its task returns,
//! so an idle session holds nothing, even when it has moved to another
//! machine and this Router hears no more of it. The next title opens a new
//! lane. Leaving and offering take the same lock, so a title offered while a
//! lane is leaving either reaches that lane, which then stays, or opens the
//! next one.
//!
//! Each title a lane is offered is numbered in offer order. A publisher that
//! waits on its title is held in the lane's entry under that number, so the
//! lane tells it how Central settled every title up to the one it last read;
//! a lane that leaves, is retired or ends tells every publisher still waiting
//! that its title was not settled.
//!
//! Once the Router offers its own title for a session, a person has named it, and a provider
//! title for that session is dropped at the offer (`N4`). That mark outlives the lane and
//! goes only when the registration ends or a lane finds there is none; after a Router
//! restart the lane learns it again from the durable record of renames.
//!
//! The registration owns this table: every path that forgets a registration
//! locally retires the session's lane, which cancels a lane still sending or
//! retrying and drops its entry. A lane that ends on its own drops its entry
//! too, so the table holds only running lanes.

use crate::session_title_settlement::{RouterTitlePublishError, TitleSettlement};
use collaboration_protocol::SessionRef;
use fleet_identity_protocol::SessionTitle;
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};
use tokio::sync::{oneshot, watch};
use tokio_util::sync::CancellationToken;

#[derive(Clone, Default)]
pub(crate) struct TitleLanes(Arc<Mutex<LaneTable>>);

#[derive(Default)]
struct LaneTable {
    next_lane: u64,
    lanes: HashMap<SessionRef, RunningLane>,
    /// Sessions a person named through the Router: no provider title is offered for them.
    manual_owned: HashSet<SessionRef>,
    /// Lane tasks that have started and not yet finished; starts at 0.
    #[cfg(any(test, feature = "test-support"))]
    running_tasks: watch::Sender<usize>,
}

struct RunningLane {
    id: LaneId,
    newest: watch::Sender<OfferedTitle>,
    /// The number the next title offered to this lane gets.
    next_offer: u64,
    /// Publishers waiting for Central to settle a title they offered.
    waiters: Vec<SettlementWaiter>,
    retired: CancellationToken,
}

struct SettlementWaiter {
    offer: TitleOffer,
    settled: oneshot::Sender<TitleSettlement>,
}

/// Tells one lane apart from a later lane for the same session.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct LaneId(u64);

/// Orders the titles one lane was offered: a later offer has a larger number.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) struct TitleOffer(u64);

/// Who gave a title a lane was offered.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum TitleOrigin {
    /// The harness named the session itself.
    Provider,
    /// A person renamed the session through the Router.
    Router,
}

/// One title a lane was offered, with its place in offer order.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct OfferedTitle {
    pub(crate) offer: TitleOffer,
    pub(crate) origin: TitleOrigin,
    pub(crate) title: SessionTitle,
}

/// What a newly opened lane's task runs with.
pub(crate) struct OpenedLane {
    pub(crate) id: LaneId,
    pub(crate) titles: watch::Receiver<OfferedTitle>,
    /// Cancelled when the session's registration ends or the producer stops.
    pub(crate) retired: CancellationToken,
}

impl TitleLanes {
    fn table(&self) -> MutexGuard<'_, LaneTable> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Hands the provider's `title` to the session's running lane, or opens a
    /// lane for it, returning what the new lane's task needs. A session the
    /// Router named keeps that name: the title is dropped.
    pub(crate) fn offer(
        &self,
        target: &SessionRef,
        title: SessionTitle,
        stopped: &CancellationToken,
    ) -> Option<OpenedLane> {
        self.offer_with(target, TitleOrigin::Provider, title, stopped, None)
    }

    /// As [`Self::offer`] for the Router's own title, which outranks every later
    /// provider title. The returned receiver is told how Central
    /// settled `title`: `Ok` once Central has stored it or a title offered
    /// after it, an error once the lane can no longer get it stored.
    pub(crate) fn offer_awaiting_settlement(
        &self,
        target: &SessionRef,
        title: SessionTitle,
        stopped: &CancellationToken,
    ) -> (Option<OpenedLane>, oneshot::Receiver<TitleSettlement>) {
        let (settled, settlement) = oneshot::channel();
        (
            self.offer_with(target, TitleOrigin::Router, title, stopped, Some(settled)),
            settlement,
        )
    }

    fn offer_with(
        &self,
        target: &SessionRef,
        origin: TitleOrigin,
        title: SessionTitle,
        stopped: &CancellationToken,
        settled: Option<oneshot::Sender<TitleSettlement>>,
    ) -> Option<OpenedLane> {
        let mut table = self.table();
        match origin {
            TitleOrigin::Router => {
                table.manual_owned.insert(target.clone());
            }
            TitleOrigin::Provider if table.manual_owned.contains(target) => return None,
            TitleOrigin::Provider => {}
        }
        if let Some(lane) = table.lanes.get_mut(target) {
            let offer = TitleOffer(lane.next_offer);
            lane.next_offer = lane.next_offer.saturating_add(1);
            lane.newest.send_replace(OfferedTitle {
                offer,
                origin,
                title,
            });
            if let Some(settled) = settled {
                lane.waiters.push(SettlementWaiter { offer, settled });
            }
            return None;
        }
        let id = LaneId(table.next_lane);
        table.next_lane = table.next_lane.wrapping_add(1);
        let offer = TitleOffer(0);
        let (newest, titles) = watch::channel(OfferedTitle {
            offer,
            origin,
            title,
        });
        let retired = stopped.child_token();
        table.lanes.insert(
            target.clone(),
            RunningLane {
                id,
                newest,
                next_offer: 1,
                waiters: settled
                    .map(|settled| SettlementWaiter { offer, settled })
                    .into_iter()
                    .collect(),
                retired: retired.clone(),
            },
        );
        #[cfg(any(test, feature = "test-support"))]
        table
            .running_tasks
            .send_modify(|count| *count = count.saturating_add(1));
        Some(OpenedLane {
            id,
            titles,
            retired,
        })
    }

    /// Lane `id` read that a person named the session before this Router run:
    /// provider titles are dropped at the offer from now on. A lane that was
    /// retired meanwhile marks nothing.
    pub(crate) fn mark_manual_owned(&self, target: &SessionRef, id: LaneId) {
        let mut table = self.table();
        if table.lanes.get(target).is_some_and(|lane| lane.id == id) {
            table.manual_owned.insert(target.clone());
        }
    }

    /// Lane `id` has Central's answer for every title up to `through`: each
    /// publisher waiting on one of them is told `outcome`.
    pub(crate) fn settle_through(
        &self,
        target: &SessionRef,
        id: LaneId,
        through: TitleOffer,
        outcome: TitleSettlement,
    ) {
        let mut table = self.table();
        if let Some(lane) = table.lanes.get_mut(target)
            && lane.id == id
        {
            let (due, waiting) = std::mem::take(&mut lane.waiters)
                .into_iter()
                .partition::<Vec<_>, _>(|waiter| waiter.offer <= through);
            lane.waiters = waiting;
            tell(due, outcome);
        }
    }

    /// The session's registration ended: its lane stops and is forgotten,
    /// nobody still waiting on it gets its title settled, and who named the
    /// session is forgotten with it, whether or not a lane is running.
    pub(crate) fn retire(&self, target: &SessionRef) {
        let mut table = self.table();
        table.manual_owned.remove(target);
        if let Some(lane) = table.lanes.remove(target) {
            lane.retired.cancel();
            tell(
                lane.waiters,
                Err(RouterTitlePublishError::RegistrationEnded),
            );
        }
    }

    /// Lane `id` has settled every title it read from `titles`. Unless a newer
    /// title reached it first, its entry goes and its task must return: true.
    /// False when a newer title is waiting, which the lane must send.
    ///
    /// Checked under the lock [`Self::offer`] sends under, so no title is
    /// offered to a lane that is leaving.
    pub(crate) fn finish_if_caught_up(
        &self,
        target: &SessionRef,
        id: LaneId,
        titles: &watch::Receiver<OfferedTitle>,
    ) -> bool {
        let mut table = self.table();
        // An error means the lane was retired and its sender dropped.
        if titles.has_changed().unwrap_or(false) {
            return false;
        }
        if table.lanes.get(target).is_some_and(|lane| lane.id == id)
            && let Some(lane) = table.lanes.remove(target)
        {
            tell(lane.waiters, Err(RouterTitlePublishError::LaneEnded));
        }
        true
    }

    /// Lane `id`'s task returned, for `why`. Its entry goes, and whoever still
    /// waits on it is told `why`, unless it already left (caught up or
    /// retired) and perhaps a newer lane for the session took its place.
    /// Called once per task, so the running count drops once.
    ///
    /// A session that is not registered has no registration whose end would
    /// forget who named it, so a mark its title left goes here.
    pub(crate) fn finish(&self, target: &SessionRef, id: LaneId, why: RouterTitlePublishError) {
        let mut table = self.table();
        if table.lanes.get(target).is_some_and(|lane| lane.id == id)
            && let Some(lane) = table.lanes.remove(target)
        {
            if why == RouterTitlePublishError::NotRegistered {
                table.manual_owned.remove(target);
            }
            tell(lane.waiters, Err(why));
        }
        #[cfg(any(test, feature = "test-support"))]
        table
            .running_tasks
            .send_modify(|count| *count = count.saturating_sub(1));
    }

    /// Whether `target` has a running lane.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn has_lane(&self, target: &SessionRef) -> bool {
        self.table().lanes.contains_key(target)
    }

    /// How many lane tasks are running.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn running_tasks(&self) -> watch::Receiver<usize> {
        self.table().running_tasks.subscribe()
    }
}

/// Tells each of `waiters` `outcome`; one that stopped waiting is skipped.
fn tell(waiters: Vec<SettlementWaiter>, outcome: TitleSettlement) {
    for waiter in waiters {
        let _gone = waiter.settled.send(outcome);
    }
}

#[cfg(test)]
#[path = "session_title_lanes_test.rs"]
mod tests;
