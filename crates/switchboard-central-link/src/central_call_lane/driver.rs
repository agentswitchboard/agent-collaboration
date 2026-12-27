//! Socket-driver interface for the Central call lane: deadline watching, writer readiness,
//! framing/flush ownership (`CallWrite`), and reply matching.

use central_link_client::ConnectionAttempt;
use central_link_protocol::{CentralCall, CentralCallReply, CorrelationId, TypedCallResult};
use router_clock::{ClockInstant, RuntimeClock};

use super::{
    CallEnding, CallEvent, CallGate, CallKey, CallPhase, CentralCallHandle, FrameExposure,
    LaneEntry, WireWriteFence,
};

impl CentralCallHandle {
    pub(crate) async fn watch_deadlines(&self, clock: &dyn RuntimeClock) {
        loop {
            let changed = self.0.deadlines_changed.notified();
            let next = self.0.lock().expire(clock.monotonic_now(), &self.0);
            if let Some(deadline) = next {
                tokio::select! {
                    () = changed => {},
                    () = clock.sleep_until(deadline) => {},
                }
            } else {
                changed.await;
            }
        }
    }

    pub(crate) async fn ready_to_write(&self, attempt: &ConnectionAttempt) {
        loop {
            let changed = self.0.writer_changed.notified();
            if self.0.lock().entries.iter().any(|entry| {
                matches!(
                    entry,
                    LaneEntry::Call(call)
                        if call.phase == CallPhase::Queued && &call.key.connection == attempt
                )
            }) {
                return;
            }
            changed.await;
        }
    }

    pub(crate) fn begin_write<'socket>(
        &self,
        connection: &ConnectionAttempt,
        now: ClockInstant,
        fence: &'socket WireWriteFence,
    ) -> Option<CallWrite<'socket>> {
        let mut calls = self.0.lock();
        calls.expire(now, &self.0);
        if calls.close_requested.as_ref() == Some(connection)
            || !matches!(&calls.gate, CallGate::Open { connection: current, .. } if current == connection)
        {
            return None;
        }
        let index = calls.entries.iter().position(|entry| {
            matches!(
                entry,
                LaneEntry::Call(call)
                    if call.phase == CallPhase::Queued && &call.key.connection == connection
            )
        })?;
        if !calls.apply_call(index, CallEvent::BeginWrite, &self.0) {
            return None;
        }
        let Some(LaneEntry::Call(entry)) = calls.entries.get_mut(index) else {
            return None;
        };
        let request = entry.queued.take()?;
        Some(CallWrite {
            handle: self.clone(),
            key: entry.key.clone(),
            deadline: entry.deadline,
            request: Some(request),
            fence,
            finished: false,
        })
    }

    pub(crate) fn answer(
        &self,
        attempt: &ConnectionAttempt,
        correlation: &CorrelationId,
        result: TypedCallResult<CentralCallReply>,
        now: ClockInstant,
    ) {
        let mut calls = self.0.lock();
        calls.expire(now, &self.0);
        let Some(index) = calls.entries.iter().position(|entry| {
            matches!(
                entry,
                LaneEntry::Call(call)
                    if call.phase == CallPhase::Written
                        && &call.key.connection == attempt
                        && &call.key.correlation == correlation
            )
        }) else {
            log::debug!("ignored Central work reply without a waiter on its connection");
            return;
        };
        let Some(LaneEntry::Call(entry)) = calls.entries.get(index) else {
            return;
        };
        let event = match result {
            TypedCallResult::Answered { reply } => match entry.expected.check(reply) {
                Ok(checked) => {
                    if matches!(&calls.gate, CallGate::Open { connection, enrollment: Some(enrollment) }
                        if connection == attempt && !checked.matches_machine(&enrollment.machine_id))
                    {
                        log::debug!("ignored Central session reply for a different machine");
                        return;
                    }
                    CallEvent::Answered(Box::new(checked))
                }
                Err(mismatch) => {
                    log::debug!("ignored mismatched Central work reply: {mismatch}");
                    return;
                }
            },
            TypedCallResult::Refused { reason } => CallEvent::RefusedByCentral(reason),
        };
        // A fault settles this call but must not rearm other parked reports.
        if !matches!(
            &event,
            CallEvent::RefusedByCentral(central_link_protocol::LinkCallRefusal::CentralFault)
        ) {
            calls.activity.send_replace(());
        }
        calls.apply_call(index, event, &self.0);
        self.0.deadlines_changed.notify_one();
    }
}

/// The active writer alone can finish the call during framing or a partially written frame.
pub(crate) struct CallWrite<'socket> {
    handle: CentralCallHandle,
    key: CallKey,
    pub(crate) deadline: ClockInstant,
    pub(crate) request: Option<Box<CentralCall>>,
    fence: &'socket WireWriteFence,
    finished: bool,
}

impl CallWrite<'_> {
    pub(crate) fn correlation(&self) -> &CorrelationId {
        &self.key.correlation
    }

    pub(crate) fn flushed(mut self) {
        self.settle(CallEvent::FlushCompleted);
    }

    pub(crate) fn ended(mut self, cause: CallEnding) {
        self.finish_with_evidence(cause);
    }

    fn finish_with_evidence(&mut self, cause: CallEnding) {
        let exposure = if self.fence.crossed() {
            FrameExposure::PossiblyWritten
        } else {
            FrameExposure::Unwritten
        };
        self.settle(CallEvent::WriteEnded { exposure, cause });
    }

    fn settle(&mut self, event: CallEvent) {
        let mut calls = self.handle.0.lock();
        if let Some(index) = calls
            .entries
            .iter()
            .position(|entry| matches!(entry, LaneEntry::Call(call) if call.key == self.key))
        {
            calls.apply_call(index, event, &self.handle.0);
            if matches!(
                calls.entries.get(index),
                Some(LaneEntry::Call(entry))
                    if entry.key == self.key
                        && entry.phase == CallPhase::Written
                        && entry.reply.is_closed()
            ) {
                calls.apply_call(
                    index,
                    CallEvent::End(CallEnding::CallerCancelled),
                    &self.handle.0,
                );
            }
        }
        self.finished = true;
        self.handle.0.deadlines_changed.notify_one();
    }
}

impl Drop for CallWrite<'_> {
    fn drop(&mut self) {
        if !self.finished {
            self.finish_with_evidence(CallEnding::DriverDropped);
        }
    }
}
