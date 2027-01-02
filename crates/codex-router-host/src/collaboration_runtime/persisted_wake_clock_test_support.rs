//! Observation and deterministic advancement of the fixture Mac's receipt marks.
use central_link_client::WelcomeClockAnchor;
use collaboration_central_tokio::test_support::MachineLinkFixture;
use router_clock::ClockNow as _;
use router_clock::{ClockInstant, ManualClock, RuntimeClock};
use runtime_primitives::{Clock, SyncTime};
use std::{future::Future, pin::Pin, sync::Arc};
use switchboard_message_custody::{
    flush_clock::{FlushJitter, MachineFlushJitter, wake_for_mark},
    flush_marks::{FLUSH_JITTER_MILLIS, next_mark_after},
};
use workspace_ids::MachineId;

pub(super) fn advance_to_flush_mark(
    clock: &ManualClock,
    anchor: WelcomeClockAnchor,
    machine: &MachineId,
    mark: SyncTime,
) {
    let jitter = MachineFlushJitter::new(machine).jitter_millis(mark);
    let deadline = clock
        .wall_deadline(mark)
        .max(wake_for_mark(anchor, mark, jitter));
    clock
        .advance(deadline.saturating_duration_since(clock.monotonic_now()))
        .unwrap();
}

pub(super) async fn fire_after_mac_due_pass(
    central: &MachineLinkFixture,
    mac_marks: &mut tokio::sync::watch::Receiver<Option<SyncTime>>,
    due: SyncTime,
) {
    let organization = central
        .host
        .central(&central.organization_id)
        .await
        .unwrap();
    let runtime = organization.runtime();
    let due_at = workspace_model::Timestamp::from_timestamp_millis(due.unix_millis()).unwrap();
    assert_eq!(
        runtime.statement_host().published_alarm().unwrap(),
        Some(due_at)
    );
    let completions = runtime.alarm_completion_count();
    let failures = runtime.alarm_failures().len();
    let mut alarm = central.hold_next_alarm().await.unwrap();

    central.clock.advance_to(due).unwrap();
    alarm.until_held().await;
    let following = next_mark_after(due);
    drop(
        mac_marks
            .wait_for(|mark| *mark == Some(following))
            .await
            .unwrap(),
    );
    central
        .clock
        .advance_to(SyncTime::from_unix_millis(
            due.unix_millis() + FLUSH_JITTER_MILLIS,
        ))
        .unwrap();
    alarm.release();
    tokio::select! {
        () = runtime.until_alarm_completed(completions + 1) => {}
        () = runtime.until_alarm_failed(failures + 1) => panic!("Central alarm failed: {:?}", runtime.alarm_failures()),
    }
}

/// Observes the Mac scheduler's wall deadlines while sharing the injected clock.
pub(super) struct MarkClock {
    pub(super) clock: Arc<dyn RuntimeClock>,
    pub(super) wall_marks: tokio::sync::watch::Sender<Option<SyncTime>>,
}

impl Clock for MarkClock {
    fn now(&self) -> SyncTime {
        self.clock.now()
    }
}

impl router_clock::ClockNow for MarkClock {
    fn utc_now(&self) -> workspace_model::Timestamp {
        self.clock.utc_now()
    }

    fn monotonic_now(&self) -> ClockInstant {
        self.clock.monotonic_now()
    }
}

impl RuntimeClock for MarkClock {
    fn wall_deadline(&self, mark: SyncTime) -> ClockInstant {
        self.wall_marks.send_replace(Some(mark));
        self.clock.wall_deadline(mark)
    }

    fn sleep_until(&self, deadline: ClockInstant) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        self.clock.sleep_until(deadline)
    }
}
