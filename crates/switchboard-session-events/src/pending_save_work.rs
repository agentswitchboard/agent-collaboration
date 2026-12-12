//! A save counted against its session's recording health before it reaches the writer's queue
//! (R48, D41): a save that must first look up Central's registration is unanswered work from
//! the moment it is published, so the time the lookup takes counts toward `Overdue`.

use std::sync::Arc;

use router_clock::ClockInstant;
use switchboard_session_log::{
    NewSessionLogEvent, SessionLogKey, SessionLogSessionInput, SessionRegistrationBinding,
};

use super::{
    EventsReceipt, LiveTextStep, SessionLogCommitFailure, SessionLogWriter,
    coalesced_events_request, events_not_queued,
};

/// One save's work, counted as its session's unanswered work since it was reserved. The count
/// passes to the queued request when the save is submitted; a save dropped before that (its
/// publication cancelled) is uncounted.
pub(crate) struct PendingSaveWork {
    writer: Arc<SessionLogWriter>,
    session: SessionLogKey,
    queued_at: ClockInstant,
    /// The count has passed to a request the writer queued or uncounted, so it is not this
    /// reservation's to release.
    handed_over: bool,
}

impl SessionLogWriter {
    /// Counts a save for `session` as unanswered work from now, before its events are ready
    /// to submit.
    pub(crate) fn reserve_pending_work(
        self: &Arc<Self>,
        session: SessionLogKey,
    ) -> PendingSaveWork {
        self.reserve_pending_work_at(session, self.clock.monotonic_now())
    }

    /// Counts a save for `session` as unanswered work anchored at `queued_at` (preserves original
    /// publication age across coalesced `LogRefused` replay for R48).
    pub(crate) fn reserve_pending_work_at(
        self: &Arc<Self>,
        session: SessionLogKey,
        queued_at: ClockInstant,
    ) -> PendingSaveWork {
        self.health_state().work_queued(&session, queued_at);
        PendingSaveWork {
            writer: Arc::clone(self),
            session,
            queued_at,
            handed_over: false,
        }
    }
}

impl PendingSaveWork {
    /// When this save's work was first reserved on the writer's clock.
    pub(crate) const fn queued_at(&self) -> ClockInstant {
        self.queued_at
    }
    /// Submits one coalesced `WriterRequest::Events` carrying every reservation in `reservations`
    /// atomically (all for the same session), so `record_health` / `queue_counted` uncount every
    /// timestamp together with zero `is_idle()` race (R48), and `publish_saved` delivers
    /// `live_at_event_count` in causal event order only on commit.
    pub(crate) fn submit_coalesced_events_with_registration(
        mut reservations: Vec<Self>,
        ensure: Option<SessionLogSessionInput>,
        registration: Option<SessionRegistrationBinding>,
        events: Vec<NewSessionLogEvent>,
        live_at_event_count: Vec<(usize, Vec<LiveTextStep>)>,
    ) -> Result<EventsReceipt, SessionLogCommitFailure> {
        let mut primary = reservations.remove(0);
        let mut extra_queued_at = Vec::with_capacity(reservations.len());
        for mut extra in reservations {
            extra.handed_over = true;
            extra_queued_at.push(extra.queued_at);
        }
        primary.handed_over = true;
        let (request, receiver) = coalesced_events_request(
            primary.session.clone(),
            ensure,
            registration,
            events,
            primary.queued_at,
            extra_queued_at,
            live_at_event_count,
        );
        primary
            .writer
            .queue_counted(request)
            .map_err(events_not_queued)?;
        Ok(receiver)
    }
}

impl Drop for PendingSaveWork {
    fn drop(&mut self) {
        if !self.handed_over {
            self.writer
                .health_state()
                .work_answered(&self.session, self.queued_at);
        }
    }
}
