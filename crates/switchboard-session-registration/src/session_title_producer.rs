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
//! A lane ends, and its entry in the registration's lane table goes with it,
//! as soon as Central has settled the newest title it was given; so does it
//! when the session's registration ends (the registration retires the lane),
//! when Central accepts no more titles for the session's attachment, when the
//! session is not a provider registration this Router holds, when the
//! enrollment's work link is gone for good, or when the producer stops. A
//! later title opens a new lane, numbered from 1; Central answers a number it
//! has passed with its own, and the lane reissues past it.

use super::{CALL_BUDGET, LIVE_REGISTRATION_RETRY, ProviderSessionRegistration};
use crate::session_title_lanes::LaneId;
use crate::session_title_projection::{SessionTitleProjection, TitleUpdateSettlement};
use collaboration_protocol::SessionRef;
use fleet_identity_protocol::{AttachmentGeneration, SessionTitle, SessionTitleError};
use switchboard_session_store::ProviderRegistrationState;
use tokio::sync::watch;
use tokio_util::{sync::CancellationToken, task::TaskTracker};
use workspace_ids::CentralSessionId;

/// Sends each registered provider session's newest title to Central.
#[derive(Clone)]
pub struct SessionTitleProducer {
    registration: ProviderSessionRegistration,
    tasks: TaskTracker,
    stopped: CancellationToken,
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
        }
    }

    /// The harness gave `target` the title `title` (`None` when it cleared
    /// it). Never waits, so a caller may hold its own locks.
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
        let Some(lane) = lanes.offer(target, title, &self.stopped) else {
            return Ok(());
        };
        let registration = self.registration.clone();
        let target = target.clone();
        self.tasks.spawn(async move {
            project_titles(&registration, &target, lane.id, lane.titles, &lane.retired).await;
            registration.title_lanes.finish(&target, lane.id);
        });
        Ok(())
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

/// One session's lane: number each newest title, send it, and settle
/// Central's answer. Returns once Central has settled the newest title and no
/// newer one is waiting, or when the session's titles can no longer be
/// projected: the lane was retired (its registration ended, or the producer
/// stopped), Central stopped accepting them, the session is not a provider
/// registration this Router holds, or the work link is gone for good.
async fn project_titles(
    registration: &ProviderSessionRegistration,
    target: &SessionRef,
    lane: LaneId,
    mut titles: watch::Receiver<SessionTitle>,
    stopped: &CancellationToken,
) {
    let Some(session_id) = registered_session(registration, target, stopped).await else {
        return;
    };
    // Provider registrations hold their first attachment; Central's fence
    // refuses the update if the session has since moved.
    let mut projection =
        SessionTitleProjection::after_registration(session_id, AttachmentGeneration::INITIAL, None);
    let mut pending = projection.observe(titles.borrow_and_update().clone());
    loop {
        if titles.has_changed().unwrap_or(false)
            && let Some(newer) = projection.observe(titles.borrow_and_update().clone())
        {
            pending = Some(newer);
        }
        let Some(update) = pending.take() else {
            // Caught up: leave, unless a newer title arrived meanwhile.
            if registration
                .title_lanes
                .finish_if_caught_up(target, lane, &titles)
            {
                return;
            }
            continue;
        };
        let answer = tokio::select! {
            biased;
            () = stopped.cancelled() => return,
            answer = registration.send_title_update(&update) => answer,
        };
        match answer {
            Ok(reply) => match projection.settle(&update, &reply) {
                TitleUpdateSettlement::Applied | TitleUpdateSettlement::Superseded => {}
                TitleUpdateSettlement::Reissue(again) => pending = Some(again),
                TitleUpdateSettlement::Stopped(_) => return,
            },
            Err(_) => {
                pending = Some(update);
                if !await_retry(registration, &mut titles, stopped).await {
                    return;
                }
            }
        }
    }
}

/// After an unanswered update, wait for a reason to send again: a newer
/// title, a new work link, or the call budget passing on the same link.
/// False when the lane must end instead.
async fn await_retry(
    registration: &ProviderSessionRegistration,
    titles: &mut watch::Receiver<SessionTitle>,
    stopped: &CancellationToken,
) -> bool {
    let current = registration.registered_link().ok();
    let retry = registration.clock.monotonic_now().after(CALL_BUDGET);
    tokio::select! {
        biased;
        () = stopped.cancelled() => false,
        changed = titles.changed() => changed.is_ok(),
        // `None` or an error: the enrollment ended or the message system stopped.
        next = registration.calls.next_registered_link(current.as_ref()) => matches!(next, Some(Ok(_))),
        () = registration.clock.sleep_until(retry) => true,
    }
}
