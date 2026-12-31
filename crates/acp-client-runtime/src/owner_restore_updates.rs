//! Route untagged ACP updates to the current restore's own stream.

use crate::acp_transport::{RestoreSelection, TransportRun};
use agent_client_protocol::Dispatch;
use provider_session_machines::session_lifecycle_machine::LoadAttempt;
use session_event_model::session_profile_codec::STATE_METHOD;
use std::sync::{Mutex, PoisonError};
use switchboard_harness_shared_mechanics::opening::OpeningInstance;
use tokio::sync::mpsc;

#[derive(Default)]
pub(crate) struct RestoreUpdates(Mutex<Vec<RestoreUpdateTap>>);

struct RestoreUpdateTap {
    run: TransportRun,
    stamp: OpeningInstance,
    session: String,
    updates: Option<mpsc::UnboundedSender<Dispatch>>,
    awaiting_reply: bool,
    saw_replay: bool,
    own_turn: bool,
    // The transport registration lives for the whole opening. Only the
    // second wire request gets a new stamp and inherits the original stream.
    registration: OpeningInstance,
    retry: Option<PendingRetry>,
    overlap: Overlap,
}

struct PendingRetry {
    first: OpeningInstance,
    attempt: LoadAttempt,
    exhausted_message: Option<&'static str>,
}

#[derive(Default)]
enum Overlap {
    #[default]
    None,
    Replaying(Vec<Dispatch>),
    EarlierRestoreSucceeded(Vec<Dispatch>),
    Fenced {
        dropped_frames: usize,
    },
    Disarmed,
}

impl RestoreUpdates {
    #[cfg(test)]
    pub(crate) fn open(
        &self,
        run: TransportRun,
        session: String,
    ) -> (OpeningInstance, mpsc::UnboundedReceiver<Dispatch>) {
        let stamp = OpeningInstance::default();
        let receive = self.open_instance(run, session, &stamp);
        (stamp, receive)
    }

    pub(crate) fn open_instance(
        &self,
        run: TransportRun,
        session: String,
        stamp: &OpeningInstance,
    ) -> mpsc::UnboundedReceiver<Dispatch> {
        let (send, receive) = mpsc::unbounded_channel();
        let mut taps = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        for earlier in taps.iter_mut().filter(|tap| tap.run == run) {
            earlier.updates = None;
        }
        taps.retain(|tap| tap.updates.is_some() || tap.awaiting_reply);
        taps.push(RestoreUpdateTap {
            run,
            stamp: stamp.clone(),
            session,
            updates: Some(send),
            awaiting_reply: true,
            own_turn: false,
            saw_replay: false,
            registration: stamp.clone(),
            retry: None,
            overlap: Overlap::None,
        });
        receive
    }

    pub(crate) fn retire(&self, run: TransportRun) {
        let mut taps = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(tap) = taps
            .iter_mut()
            .rev()
            .find(|tap| tap.run == run && tap.updates.is_some())
        {
            tap.updates = None;
        }
        taps.retain(|tap| tap.updates.is_some() || tap.awaiting_reply);
    }

    pub(crate) fn retire_instance(&self, run: TransportRun, stamp: &OpeningInstance) {
        let mut taps = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        for tap in taps.iter_mut().filter(|tap| tap.registered(run, stamp)) {
            tap.updates = None;
        }
        taps.retain(|tap| tap.updates.is_some() || tap.awaiting_reply);
    }

    pub(crate) fn discard_unoffered(&self, run: TransportRun, stamp: &OpeningInstance) {
        let mut taps = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        taps.retain(|tap| !tap.names(run, stamp));
    }

    pub(crate) fn reply_settled(&self, run: TransportRun, stamp: &OpeningInstance) {
        let mut taps = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        Self::settle(&mut taps, run, stamp, false);
    }

    pub(crate) fn retry_if_silent(
        &self,
        run: TransportRun,
        first: &OpeningInstance,
        attempt: LoadAttempt,
        exhausted_message: Option<&'static str>,
    ) -> Option<OpeningInstance> {
        let mut taps = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let earlier = taps.iter_mut().find(|tap| tap.names(run, first))?;
        if !earlier.awaiting_reply || earlier.saw_replay || earlier.retry.is_some() {
            return None;
        }
        let updates = earlier.updates.take()?;
        let session = earlier.session.clone();
        let stamp = OpeningInstance::default();
        taps.push(RestoreUpdateTap {
            run,
            session,
            stamp: stamp.clone(),
            updates: Some(updates),
            awaiting_reply: true,
            own_turn: false,
            saw_replay: false,
            registration: first.clone(),
            retry: Some(PendingRetry {
                first: first.clone(),
                attempt,
                exhausted_message,
            }),
            overlap: Overlap::Replaying(Vec::new()),
        });
        Some(stamp)
    }

    pub(crate) fn silent_restore_message(
        &self,
        run: TransportRun,
        attempt: LoadAttempt,
    ) -> Option<&'static str> {
        // Settling the first reply removes the retry link under this same lock.
        let taps = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let tap = taps
            .iter()
            .find(|tap| tap.run == run && tap.updates.is_some())?;
        let retry = tap.retry.as_ref()?;
        if retry.attempt != attempt || !tap.awaiting_reply || tap.saw_replay {
            return None;
        }
        retry.exhausted_message
    }

    // The SDK acknowledges an ordered reply in its final poll. Serialize
    // that poll and the boundary with ingress, never across a suspension.
    pub(crate) async fn ordered_reply<T, E>(
        &self,
        run: TransportRun,
        stamp: &OpeningInstance,
        reply: impl Future<Output = Result<T, E>>,
    ) -> Result<T, E> {
        let mut reply = std::pin::pin!(reply);
        std::future::poll_fn(|cx| {
            let mut taps = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            let result = std::task::ready!(reply.as_mut().poll(cx));
            Self::settle(&mut taps, run, stamp, result.is_ok());
            std::task::Poll::Ready(result)
        })
        .await
    }

    fn settle(
        taps: &mut Vec<RestoreUpdateTap>,
        run: TransportRun,
        stamp: &OpeningInstance,
        success: bool,
    ) {
        for tap in taps.iter_mut().filter(|tap| tap.run == run) {
            if tap.stamp.is_same_as(stamp) {
                tap.awaiting_reply = false;
                if let Overlap::Replaying(frames) | Overlap::EarlierRestoreSucceeded(frames) =
                    std::mem::take(&mut tap.overlap)
                    && success
                    && let Some(updates) = &tap.updates
                {
                    for frame in frames {
                        let _retired = updates.send(frame);
                    }
                    if tap.retry.is_some() {
                        tap.overlap = Overlap::Fenced { dropped_frames: 0 };
                    }
                }
            } else if tap
                .retry
                .as_ref()
                .is_some_and(|retry| retry.first.is_same_as(stamp))
            {
                tap.retry = None;
                if let Overlap::Replaying(frames) = &mut tap.overlap {
                    if success {
                        tap.overlap = Overlap::EarlierRestoreSucceeded(std::mem::take(frames));
                    }
                } else {
                    tap.disarm(false);
                }
            }
        }
        taps.retain(|tap| tap.updates.is_some() || tap.awaiting_reply);
    }

    pub(crate) fn prompt_dispatched(&self, run: TransportRun) {
        for tap in self
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter_mut()
            .filter(|tap| tap.run == run && tap.updates.is_some())
        {
            tap.disarm(true);
        }
    }

    #[cfg(test)]
    pub(crate) fn forward(
        &self,
        session: &str,
        selected: RestoreSelection,
        message: Dispatch,
    ) -> Option<Dispatch> {
        self.forward_with_signal(session, selected, message, None, false)
    }

    pub(crate) fn forward_with_signal(
        &self,
        session: &str,
        selected: RestoreSelection,
        message: Dispatch,
        signal: Option<crate::OwnTurnSignal>,
        active_turn: bool,
    ) -> Option<Dispatch> {
        let mut taps = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let RestoreSelection::Registered { run, instance } = selected {
            let index = taps.iter().position(|tap| {
                tap.registered(run, &instance) && tap.session == session && tap.updates.is_some()
            })?;
            let state = matches!(&message, Dispatch::Notification(n) if n.method()==STATE_METHOD);
            let earlier_pending = state
                && taps
                    .iter()
                    .take(index)
                    .any(|tap| tap.session == session && tap.awaiting_reply);
            let tap = taps.get_mut(index)?;
            if let Overlap::Fenced { dropped_frames } = &mut tap.overlap {
                if let Some(turn) = signal {
                    tap.own_turn = turn == crate::OwnTurnSignal::Works;
                } else if !active_turn && !tap.own_turn {
                    *dropped_frames += 1;
                    return None;
                }
            }
            if earlier_pending && !matches!(tap.overlap, Overlap::Disarmed | Overlap::Fenced { .. })
            {
                return None;
            }
            if !state {
                tap.saw_replay = true;
            }
            match &mut tap.overlap {
                Overlap::Replaying(frames) => frames.push(message),
                Overlap::EarlierRestoreSucceeded(frames) if !state => {
                    frames.clear();
                    tap.overlap = Overlap::Replaying(vec![message]);
                }
                Overlap::EarlierRestoreSucceeded(frames) => frames.push(message),
                _ => {
                    if let Some(updates) = &tap.updates {
                        let _retired = updates.send(message);
                    }
                }
            }
            return None;
        }
        if matches!(selected, RestoreSelection::NoRoute)
            && taps.iter().any(|tap| tap.session == session)
        {
            return None;
        }
        Some(message)
    }
}

impl RestoreUpdateTap {
    fn registered(&self, run: TransportRun, stamp: &OpeningInstance) -> bool {
        self.run == run && self.registration.is_same_as(stamp)
    }
    fn disarm(&mut self, prompt: bool) {
        if let Overlap::Fenced { dropped_frames } = self.overlap {
            if dropped_frames > 0 || prompt {
                tracing::info!(dropped_frames, prompt, "closed late restore replay fence");
            }
            self.overlap = Overlap::Disarmed;
        }
    }
    fn names(&self, run: TransportRun, stamp: &OpeningInstance) -> bool {
        self.run == run && self.stamp.is_same_as(stamp)
    }
}

#[cfg(test)]
#[path = "owner_restore_updates_test.rs"]
mod tests;
