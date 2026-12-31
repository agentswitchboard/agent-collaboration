//! The Router's live title producer (`sessions/DEL-22`, R57): the newest
//! title a provider harness gives one of its registered sessions reaches
//! Central, in order, across lost answers, link changes and Router restarts.
//!
//! A session has at most one lane: a task holding the session's
//! [`SessionTitleProjection`] that sends one update at a time through
//! [`ProviderSessionRegistration::send_title_update`]. Observing a title only
//! replaces the lane's newest title, so it never waits, and a lane that is
//! waiting on Central sends only the newest title it has seen.
//!
//! The Router's own title (`session-stream/DEL-15`, R75) goes through the
//! same lane, so one projection numbers every title Central sees for the
//! session. Its publisher waits for Central's settlement:
//! [`SessionTitleProducer::publish_router_title`] answers `Ok` only once
//! Central has stored that title, or a title offered after it (Central then
//! holds the newer one, and an older title must never replace it), and an
//! error as soon as an attempt to send it goes unanswered, the lane ends
//! without settling it, or the call budget passes. The lane keeps sending in
//! the background; the publisher's durable record of the owed title is what
//! survives a restart.
//!
//! A person's rename outranks the harness (`N4`): once the Router has offered its own title
//! for a session, no provider title for it is taken. A lane cannot know of a rename made
//! before this Router run, so before it sends a provider title it asks
//! [`ManualTitleOwnership`]. While that record cannot be read the lane holds the title and
//! asks again on the injected clock; it never sends a title it could not check.
//!
//! A lane ends, and its entry in the registration's lane table goes with it,
//! as soon as Central has settled the newest title it was given; so does it
//! when the session's registration ends (the registration retires the lane),
//! when Central accepts no more titles for the session's attachment, when the
//! session is not a provider registration this Router holds, when the
//! enrollment's work link is gone for good, or when the producer stops. A
//! later title opens a new lane, numbered from 1; Central answers a number it
//! has passed with its own, and the lane reissues past it.

use super::{CALL_BUDGET, LIVE_REGISTRATION_RETRY, ProviderSessionRegistration};
use crate::manual_title_ownership::{ManualTitleCheckError, ManualTitleOwnership};
use crate::session_title_lanes::{LaneId, OfferedTitle, OpenedLane, TitleOrigin};
use crate::session_title_projection::{SessionTitleProjection, TitleUpdateSettlement};
use crate::session_title_settlement::RouterTitlePublishError;
use collaboration_protocol::SessionRef;
use fleet_identity_protocol::{AttachmentGeneration, SessionTitle, SessionTitleError};
use std::sync::Arc;
use switchboard_session_store_contracts::ProviderRegistrationState;
use tokio::sync::watch;
use tokio_util::{sync::CancellationToken, task::TaskTracker};
use workspace_ids::CentralSessionId;

/// Sends each registered provider session's newest title to Central.
#[derive(Clone)]
pub struct SessionTitleProducer {
    registration: ProviderSessionRegistration,
    tasks: TaskTracker,
    stopped: CancellationToken,
    /// `None` where the Router keeps no titles of its own, so none can be renamed.
    renames: Option<Arc<dyn ManualTitleOwnership>>,
}

/// Why a provider title was not taken for projection.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum IgnoredProviderTitle {
    /// The harness cleared its title; Central keeps a session's last title.
    #[error("the provider cleared the session title")]
    Cleared,
    #[error("the provider title is not a session title: {0}")]
    Invalid(SessionTitleError),
}

/// The Central session `target` is registered as, once its registration is
/// saved. Waits while the registration is still being made.
async fn registered_session(
    registration: &ProviderSessionRegistration,
    target: &SessionRef,
    stopped: &CancellationToken,
) -> Option<CentralSessionId> {
    loop {
        let state = registration
            .store
            .lock()
            .await
            .provider_registration_state(target)
            .await;
        match state {
            Ok(Some(ProviderRegistrationState::Registered { binding, .. })) => {
                return Some(binding.central_session_id);
            }
            // Still registering, or the store was briefly unavailable.
            Ok(Some(ProviderRegistrationState::Launched { .. })) | Err(_) => {}
            Ok(
                None
                | Some(ProviderRegistrationState::Legacy | ProviderRegistrationState::Ended { .. }),
            ) => return None,
        }
        let retry = registration
            .clock
            .monotonic_now()
            .after(LIVE_REGISTRATION_RETRY);
        tokio::select! {
            biased;
            () = stopped.cancelled() => return None,
            () = registration.clock.sleep_until(retry) => {}
        }
    }
}

impl SessionTitleProducer {
    /// The producer for `registration`'s sessions. Its lanes run on `tasks`
    /// and end when `stopped` is cancelled.
    #[must_use]
    pub fn new(
        registration: ProviderSessionRegistration,
        tasks: TaskTracker,
        stopped: CancellationToken,
    ) -> Self {
        Self {
            registration,
            tasks,
            stopped,
            renames: None,
        }
    }

    /// Asks `renames` before sending a provider title, so a rename made before
    /// this Router run still outranks it.
    #[must_use]
    pub fn with_manual_title_ownership(mut self, renames: Arc<dyn ManualTitleOwnership>) -> Self {
        self.renames = Some(renames);
        self
    }

    /// The harness gave `target` the title `title` (`None` when it cleared
    /// it). Never waits, so a caller may hold its own locks. A session a person
    /// renamed through the Router keeps that name, and the title is dropped.
    ///
    /// # Errors
    ///
    /// Returns why the title was not taken: a cleared title, or one Central
    /// would not store.
    pub fn observe_provider_title(
        &self,
        target: &SessionRef,
        title: Option<&str>,
    ) -> Result<(), IgnoredProviderTitle> {
        let title = title
            .ok_or(IgnoredProviderTitle::Cleared)?
            .parse::<SessionTitle>()
            .map_err(IgnoredProviderTitle::Invalid)?;
        if self.stopped.is_cancelled() {
            return Ok(());
        }
        let lanes = &self.registration.title_lanes;
        if let Some(lane) = lanes.offer(target, title, &self.stopped) {
            self.run_lane(target, lane);
        }
        Ok(())
    }

    /// Sends the Router's own title `title` for `target` through the
    /// session's one lane and waits until Central has settled it, at most
    /// the call budget on the injected clock. `Ok` means Central stores this
    /// title or one offered after it.
    ///
    /// # Errors
    ///
    /// Every error leaves the title owed: the title is not a session title,
    /// the producer stopped, the session is not a registration this Router
    /// holds or its registration ended, an attempt went unanswered, Central
    /// accepts no more titles for the session, the work link is gone, the
    /// lane ended, or the budget passed first.
    pub async fn publish_router_title(
        &self,
        target: &SessionRef,
        title: &str,
    ) -> Result<(), RouterTitlePublishError> {
        let title = title
            .parse::<SessionTitle>()
            .map_err(RouterTitlePublishError::Invalid)?;
        if self.stopped.is_cancelled() {
            return Err(RouterTitlePublishError::ProducerStopped);
        }
        let budget = self.registration.clock.monotonic_now().after(CALL_BUDGET);
        let (opened, settlement) =
            self.registration
                .title_lanes
                .offer_awaiting_settlement(target, title, &self.stopped);
        if let Some(lane) = opened {
            self.run_lane(target, lane);
        }
        tokio::select! {
            biased;
            settled = settlement => settled.unwrap_or(Err(RouterTitlePublishError::LaneEnded)),
            () = self.stopped.cancelled() => Err(RouterTitlePublishError::ProducerStopped),
            () = self.registration.clock.sleep_until(budget) => {
                Err(RouterTitlePublishError::BudgetElapsed)
            }
        }
    }

    /// Runs a newly opened lane for `target` until it ends, then forgets it.
    fn run_lane(&self, target: &SessionRef, lane: OpenedLane) {
        let registration = self.registration.clone();
        let renames = self.renames.clone();
        let target = target.clone();
        self.tasks.spawn(async move {
            let why = project_titles(
                &registration,
                renames.as_deref(),
                &target,
                lane.id,
                lane.titles,
                &lane.retired,
            )
            .await;
            registration.title_lanes.finish(&target, lane.id, why);
        });
    }

    /// Whether `target` has a running title lane.
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn has_title_lane(&self, target: &SessionRef) -> bool {
        self.registration.title_lanes.has_lane(target)
    }

    /// How many title lane tasks are running.
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn running_title_lanes(&self) -> watch::Receiver<usize> {
        self.registration.title_lanes.running_tasks()
    }
}

/// What a lane does with a title it read.
enum TitleAdmission {
    /// Project it to Central.
    Send,
    /// A person renamed the session through the Router: drop the provider's title.
    Outranked,
    /// Who names the session could not be read: keep the title and ask again.
    Hold,
}

/// Whether a title from `origin` may name `target` at Central now.
async fn admit_title(
    renames: Option<&dyn ManualTitleOwnership>,
    target: &SessionRef,
    origin: TitleOrigin,
) -> TitleAdmission {
    match (origin, renames) {
        (TitleOrigin::Router, _) | (TitleOrigin::Provider, None) => TitleAdmission::Send,
        (TitleOrigin::Provider, Some(renames)) => match renames.has_manual_title(target).await {
            Ok(false) => TitleAdmission::Send,
            Ok(true) => TitleAdmission::Outranked,
            Err(ManualTitleCheckError::Unavailable) => TitleAdmission::Hold,
        },
    }
}

/// Waits for a title the lane has not read, and leaves it unread for the lane's
/// loop: `changed` alone would mark it seen, and the lane would never read it.
/// An error when the lane was retired and its sender dropped.
async fn newer_title(
    titles: &mut watch::Receiver<OfferedTitle>,
) -> Result<(), RouterTitlePublishError> {
    titles
        .changed()
        .await
        .map_err(|_| RouterTitlePublishError::RegistrationEnded)?;
    titles.mark_changed();
    Ok(())
}

/// While who names the session cannot be read, wait before asking again: a
/// newer title, or [`LIVE_REGISTRATION_RETRY`] passing. An error when the lane must
/// end instead, saying why.
async fn await_owner_retry(
    registration: &ProviderSessionRegistration,
    titles: &mut watch::Receiver<OfferedTitle>,
    stopped: &CancellationToken,
) -> Result<(), RouterTitlePublishError> {
    let retry = registration
        .clock
        .monotonic_now()
        .after(LIVE_REGISTRATION_RETRY);
    tokio::select! {
        biased;
        () = stopped.cancelled() => Err(RouterTitlePublishError::ProducerStopped),
        newer = newer_title(titles) => newer,
        () = registration.clock.sleep_until(retry) => Ok(()),
    }
}

/// One session's lane: number each newest title, send it, and settle
/// Central's answer, telling the title's publishers. Returns once Central has
/// settled the newest title and no newer one is waiting, or when the
/// session's titles can no longer be projected: the lane was retired (its
/// registration ended, or the producer stopped), Central stopped accepting
/// them, the session is not a provider registration this Router holds, or
/// the work link is gone for good. Returns why, for publishers still waiting.
async fn project_titles(
    registration: &ProviderSessionRegistration,
    renames: Option<&dyn ManualTitleOwnership>,
    target: &SessionRef,
    lane: LaneId,
    mut titles: watch::Receiver<OfferedTitle>,
    stopped: &CancellationToken,
) -> RouterTitlePublishError {
    let lanes = &registration.title_lanes;
    let Some(session_id) = registered_session(registration, target, stopped).await else {
        return if stopped.is_cancelled() {
            RouterTitlePublishError::ProducerStopped
        } else {
            RouterTitlePublishError::NotRegistered
        };
    };
    // Provider registrations hold their first attachment; Central's fence
    // refuses the update if the session has since moved.
    let mut projection =
        SessionTitleProjection::after_registration(session_id, AttachmentGeneration::INITIAL, None);
    let first = titles.borrow_and_update().clone();
    // The newest offer this lane has read; every update it sends carries
    // that offer's title, so Central's answer settles every offer up to it.
    let mut last_read = first.offer;
    // A title read from the lane and not yet admitted to the projection.
    let mut unread = Some(first);
    let mut retry_attempt = 0_usize;
    let mut owed = None;
    let mut pending = None;
    // Whether Central stores the newest title this lane has read.
    let mut central_has_newest = false;
    loop {
        if titles.has_changed().unwrap_or(false) {
            retry_attempt = 0;
            owed = None;
            unread = Some(titles.borrow_and_update().clone());
        }
        if let Some(offered) = unread.take() {
            last_read = offered.offer;
            let admission = tokio::select! {
                biased;
                () = stopped.cancelled() => return RouterTitlePublishError::ProducerStopped,
                admission = admit_title(renames, target, offered.origin) => admission,
            };
            match admission {
                TitleAdmission::Send => {
                    if let Some(newer) = projection.observe(offered.title) {
                        pending = Some(newer);
                        central_has_newest = false;
                    } else if pending.is_none() && !central_has_newest {
                        // The same text as an update an outranked title
                        // discarded: Central was never seen to store it.
                        pending = projection.renumber_newest();
                    }
                }
                TitleAdmission::Outranked => {
                    // Send nothing the provider gave, and leave below unless a
                    // rename reached the lane while the record was read.
                    lanes.mark_manual_owned(target, lane);
                    pending = None;
                    central_has_newest = false;
                }
                TitleAdmission::Hold => {
                    if let Err(why) = await_owner_retry(registration, &mut titles, stopped).await {
                        return why;
                    }
                    unread = Some(offered);
                    continue;
                }
            }
        }
        let Some(update) = pending.take() else {
            // Caught up: the titles read since Central's last answer repeat
            // the title it stores. Leave, unless a newer title arrived.
            if central_has_newest {
                lanes.settle_through(target, lane, last_read, Ok(()));
            }
            if lanes.finish_if_caught_up(target, lane, &titles) {
                return RouterTitlePublishError::LaneEnded;
            }
            continue;
        };
        let attempted_link = registration.registered_link().ok();
        let answer = tokio::select! {
            biased;
            () = stopped.cancelled() => return RouterTitlePublishError::ProducerStopped,
            answer = registration.send_title_update(&update) => answer,
        };
        if answer.is_ok() {
            owed = None;
            retry_attempt = 0;
        }
        match answer {
            Ok(reply) => match projection.settle(&update, &reply) {
                TitleUpdateSettlement::Applied => {
                    central_has_newest = true;
                    lanes.settle_through(target, lane, last_read, Ok(()));
                }
                TitleUpdateSettlement::Superseded => {}
                TitleUpdateSettlement::Reissue(again) => pending = Some(again),
                TitleUpdateSettlement::Stopped(why) => {
                    return RouterTitlePublishError::ProjectionStopped(why);
                }
            },
            Err(not_answered) => {
                lanes.settle_through(
                    target,
                    lane,
                    last_read,
                    Err(RouterTitlePublishError::NotAnswered(not_answered)),
                );
                pending = Some(update);
                let retry_at = crate::EVENT_RETRIES
                    .get(retry_attempt)
                    .map(|delay| registration.clock.monotonic_now().after(*delay));
                if retry_at.is_none() {
                    if owed.is_none() {
                        owed = registration.calls.owed_work_slot();
                    }
                    if let Some(slot) = &owed {
                        slot.after_fast_retries((), registration.clock.monotonic_now());
                    }
                }
                match await_retry(
                    &registration.calls,
                    attempted_link.as_ref(),
                    &mut titles,
                    stopped,
                    registration.clock.as_ref(),
                    (retry_at, owed.as_ref()),
                )
                .await
                {
                    Ok(TitleWake::Retry) => {
                        retry_attempt = (retry_attempt + 1).min(crate::EVENT_RETRIES.len())
                    }
                    Ok(TitleWake::Event) => {
                        retry_attempt = 0;
                        owed = None;
                    }
                    Err(why) => return why,
                }
            }
        }
    }
}

enum TitleWake {
    Retry,
    Event,
}

async fn wait_title_retry(
    clock: &dyn router_clock::RuntimeClock,
    retry_at: Option<router_clock::ClockInstant>,
) {
    match retry_at {
        Some(at) => clock.sleep_until(at).await,
        None => std::future::pending().await,
    }
}

async fn await_retry(
    calls: &switchboard_message_system::CentralWorkPort,
    current: Option<&switchboard_message_system::RegisteredWorkLink>,
    titles: &mut watch::Receiver<OfferedTitle>,
    stopped: &CancellationToken,
    clock: &dyn router_clock::RuntimeClock,
    (retry_at, owed): (
        Option<router_clock::ClockInstant>,
        Option<&switchboard_message_system::OwedWorkSlot<()>>,
    ),
) -> Result<TitleWake, RouterTitlePublishError> {
    tokio::select! {
        biased;
        () = stopped.cancelled() => Err(RouterTitlePublishError::ProducerStopped),
        newer = newer_title(titles) => newer.map(|()| TitleWake::Event),
        // `None` or an error: the enrollment ended or the message system stopped.
        next = calls.next_registered_link(current) => match next {
            Some(Ok(_)) => Ok(TitleWake::Event),
            _ => Err(RouterTitlePublishError::LinkGone),
        },
        _ = switchboard_message_system::OwedWorkSlot::wait_if_present(owed) => Ok(TitleWake::Retry),
        () = wait_title_retry(clock, retry_at) => Ok(TitleWake::Retry),
    }
}

#[cfg(test)]
#[path = "session_title_producer_test.rs"]
mod tests;
