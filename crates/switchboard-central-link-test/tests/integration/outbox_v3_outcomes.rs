//! V3 against a real Tokio Central on one manual clock: what a sending session is told about its
//! own writes (R13), and a direct message that still waits after fifteen minutes (R10).
//!
//! Two fixture Macs enter at the real message-system front with fixture-admitted sessions. The
//! sender's managed session is a fixture writer that keeps each write-outcome entry it is
//! offered. Clock jumps longer than a minute happen only while the Macs that would otherwise
//! need a live link are closed; a running sender's clock moves only while its link driver is
//! parked on time (`quiet_link_clock`).
#![expect(
    clippy::panic,
    reason = "The journey reports the exact unexpected wire or custody outcome."
)]

use router_clock::ClockNow as _;
use std::{
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};

use central_link_client::WelcomeClockAnchor;
use central_link_protocol::ReplyPayload;
use collaboration_central_tokio::test_support::{MachineLinkFixture, start_machine_link_fixture};
use router_clock::{ManualClock, RuntimeClock};
use runtime_primitives::{Clock, SyncTime};
use switchboard_machine_core_store::{InboxStore, MACHINE_LOCAL_DATABASE, MachineLocalStore};
use switchboard_machine_enrollment::{EnrollmentId, MachineId as EnrolledMachineId};
use switchboard_message_custody::{
    custody_task::CustodyTaskEvent,
    flush_clock::{FlushJitter, MachineFlushJitter, wake_for_mark},
    flush_marks::next_mark_after,
    handover_notice::ManagedNoticePort,
    outbox_dispatch::FlushReport,
};
use switchboard_message_system::{
    CloseReport,
    test_support::{
        AdmittedLocalSession, DirectMessageWrite, EPOCH, EnrolledFixtureMac, KnownRecipient,
        MessageSendOutcome, MessageUnitPort, RenewableFixtureRefresh, RunningFixtureMac,
    },
};
use tokio::sync::mpsc;
use workspace_ids::{MessageId, RequestId, SessionRef};
use workspace_model::central_mail::{CentralMailAnswer, CentralMailResult};

use super::{
    first_message_local::move_clock,
    managed_prompt_fixture::{ManagedPromptPort, NoticeResultScript},
    message_unit_fixture::{grant_at_central, grant_for_enrollment, start_mac},
    quiet_link_clock::advance_quietly,
};

const MINUTE: Duration = Duration::from_secs(60);

fn request(tail: u16) -> RequestId {
    format!("019f0000-0000-7000-8000-00000000{tail:04x}")
        .parse()
        .unwrap()
}

/// A fixture Mac and the enrollment Central granted it, so a journey can renew its bearer.
struct Enrolled {
    mac: EnrolledFixtureMac,
    machine: EnrolledMachineId,
    enrollment: EnrollmentId,
    refresh: Option<RenewableFixtureRefresh>,
}

async fn enroll(central: &MachineLinkFixture, name: &str, approval: RequestId) -> Enrolled {
    let granted = Arc::new(Mutex::new(None));
    let record = granted.clone();
    let mac = EnrolledFixtureMac::enroll(
        central.root_path(),
        name,
        central.clock.clone(),
        central.organization_id.as_str().parse().unwrap(),
        move |machine| async move {
            let (enrollment, bearer) = grant_at_central(central, &machine, approval).await;
            *record.lock().unwrap_or_else(PoisonError::into_inner) = Some((machine, enrollment));
            (enrollment, bearer)
        },
    )
    .await;
    let (machine, enrollment) = granted
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()
        .unwrap();
    Enrolled {
        mac,
        machine,
        enrollment,
        refresh: None,
    }
}

impl Enrolled {
    /// Starts the Mac. A restart first renews its bearer, as sign-in would grant one after a
    /// long time offline; every start shares the same refresh source.
    async fn start(
        &mut self,
        central: &MachineLinkFixture,
        notice: Option<Arc<ManagedPromptPort>>,
    ) -> RunningFixtureMac {
        if let Some(refresh) = &self.refresh {
            refresh.renew(grant_for_enrollment(central, &self.machine, self.enrollment).await);
        }
        let directory = Arc::new(KnownRecipient(self.mac.address.session_id.clone()));
        let notice = notice.map(|port| -> Arc<dyn ManagedNoticePort> { port });
        let running = start_mac(&self.mac, central, directory, notice, &[]).await;
        self.refresh = Some(running.refresh.clone());
        running
    }

    fn session(&self) -> AdmittedLocalSession {
        AdmittedLocalSession::admitted_by_local_session_directory(self.mac.address.clone())
    }
}

/// The sender session's writer: open or not, it keeps every outcome entry it writes.
fn sender_session(
    clock: &Arc<ManualClock>,
    open: bool,
) -> (Arc<ManagedPromptPort>, Arc<AtomicBool>) {
    let (offers, _ignored) = mpsc::unbounded_channel();
    let enabled = Arc::new(AtomicBool::new(open));
    let port = Arc::new(ManagedPromptPort {
        clock: clock.clone(),
        enabled: enabled.clone(),
        calls: Arc::new(AtomicUsize::new(0)),
        offers,
        result: NoticeResultScript::ReturnWriterTake,
        outcome_entries: Arc::default(),
    });
    (port, enabled)
}

async fn send(
    mac: &RunningFixtureMac,
    from: &AdmittedLocalSession,
    request: RequestId,
    to: &SessionRef,
) -> SyncTime {
    let sent = mac
        .front
        .submit(
            from,
            DirectMessageWrite {
                request_id: request,
                to: to.clone(),
                body: "V3 outbox journey".to_owned().try_into().unwrap(),
            },
        )
        .await
        .unwrap();
    let MessageSendOutcome::InOutbox { flush_at, .. } = sent else {
        panic!("a direct message must be accepted into the outbox: {sent:?}");
    };
    SyncTime::from_unix_millis(flush_at.timestamp_millis())
}

/// Moves to the Mac's flush wake for `mark` once its custody waits for it, while its link is
/// parked on time. A send made inside its mark's open window, after this Mac's jittered wake,
/// is flushed at once: custody never parks on a wake already past, so there is nothing to wait
/// for or move to. The jitter comes from the machine id each run enrolls, so either case occurs.
async fn to_flush_wake(
    clock: &ManualClock,
    mac: &mut RunningFixtureMac,
    machine: &workspace_ids::MachineId,
    mark: SyncTime,
) {
    let anchor = WelcomeClockAnchor {
        central_time: clock.utc_now(),
        observed_at: clock.monotonic_now(),
    };
    let wake = wake_for_mark(
        anchor,
        mark,
        MachineFlushJitter::new(machine).jitter_millis(mark),
    );
    if wake <= clock.monotonic_now() {
        return;
    }
    clock.not_due_check_now(wake).await;
    advance_quietly(clock, &mut [&mut mac.driver_waits], wake).await;
}

/// The next flush report that satisfies `wanted`, passing over receipts, diagnostics and
/// reports that do not.
async fn flush_where(
    events: &mut mpsc::UnboundedReceiver<CustodyTaskEvent>,
    wanted: impl Fn(&FlushReport) -> bool,
) -> FlushReport {
    loop {
        match events.recv().await {
            Some(CustodyTaskEvent::Flush(report)) if wanted(&report) => return report,
            Some(CustodyTaskEvent::Failed(error)) => panic!("custody failed: {error}"),
            Some(_) => {}
            None => panic!("custody stopped before the expected flush"),
        }
    }
}

fn queued_message(report: &FlushReport, request: &RequestId) -> MessageId {
    let Some(answer) = report
        .answered
        .iter()
        .find(|answer| &answer.request == request)
    else {
        panic!("no answer for {request}: {report:?}");
    };
    let ReplyPayload::Mail(CentralMailResult::Done(CentralMailAnswer::Queued { message_id })) =
        &answer.reply
    else {
        panic!("Central did not queue {request}: {:?}", answer.reply);
    };
    message_id.clone()
}

/// Moves to the next mark while the sender's link is parked, then waits until the sender
/// session holds `count` entries.
async fn entries_by_next_mark(
    clock: &ManualClock,
    mac: &mut RunningFixtureMac,
    port: &ManagedPromptPort,
    count: usize,
) -> Vec<String> {
    let mark = clock.wall_deadline(next_mark_after(clock.now()));
    advance_quietly(clock, &mut [&mut mac.driver_waits], mark).await;
    loop {
        let entries = port.outcome_entries();
        if entries.len() >= count {
            return entries;
        }
        tokio::task::yield_now().await;
    }
}

/// Runs the following mark and checks no further entry is offered.
async fn assert_no_further_entry(
    clock: &ManualClock,
    mac: &mut RunningFixtureMac,
    port: &ManagedPromptPort,
    count: usize,
) {
    let mark = next_mark_after(clock.now());
    advance_quietly(
        clock,
        &mut [&mut mac.driver_waits],
        clock.wall_deadline(mark),
    )
    .await;
    clock
        .not_due_check_now(clock.wall_deadline(next_mark_after(mark)))
        .await;
    for _ in 0..64 {
        tokio::task::yield_now().await;
    }
    assert_eq!(
        port.outcome_entries().len(),
        count,
        "{:?}",
        port.outcome_entries()
    );
}

#[tokio::test]
async fn v3_r13_ten_sends_in_one_minute_reach_the_sender_as_one_outcome_entry() {
    // Arrange
    let clock = Arc::new(ManualClock::new(EPOCH.parse().unwrap()));
    let central = start_machine_link_fixture(clock.clone()).await.unwrap();
    let mut sender = enroll(&central, "v3-r13-sender", request(0xd131)).await;
    let mut recipient = enroll(&central, "v3-r13-recipient", request(0xd132)).await;
    let (port, _open) = sender_session(&clock, true);
    let mut mac_a = sender.start(&central, Some(port.clone())).await;
    let mac_b = recipient.start(&central, None).await;
    let from = sender.session();

    // Act: ten sends inside one minute.
    let mut marks = Vec::new();
    for index in 0..10 {
        marks.push(
            send(
                &mac_a,
                &from,
                request(0xd100 + index),
                &recipient.mac.address,
            )
            .await,
        );
    }
    to_flush_wake(&clock, &mut mac_a, &sender.mac.address.machine_id, marks[0]).await;
    let flush = flush_where(&mut mac_a.events, |report| !report.answered.is_empty()).await;
    let entries = entries_by_next_mark(&clock, &mut mac_a, &port, 1).await;

    // Assert
    assert!(marks.iter().all(|mark| *mark == marks[0]), "{marks:?}");
    assert!(flush.issues.is_empty(), "{:?}", flush.issues);
    for index in 0..10 {
        queued_message(&flush, &request(0xd100 + index));
    }
    assert_eq!(entries, vec!["Outbox outcomes: 10 accepted.".to_owned()]);
    assert_no_further_entry(&clock, &mut mac_a, &port, 1).await;
    assert_eq!(mac_a.system.close().await, CloseReport::Closed);
    assert_eq!(mac_b.system.close().await, CloseReport::Closed);
    central.close().await.unwrap();
}

#[tokio::test]
async fn v3_r10_a_recipient_back_after_fifteen_minutes_gets_both_messages_and_the_sender_is_told_once()
 {
    // Arrange: the recipient's Mac registers its session, then goes offline.
    let clock = Arc::new(ManualClock::new(EPOCH.parse().unwrap()));
    let central = start_machine_link_fixture(clock.clone()).await.unwrap();
    let mut sender = enroll(&central, "v3-r10-sender", request(0xd101)).await;
    let mut recipient = enroll(&central, "v3-r10-recipient", request(0xd102)).await;
    let to = recipient.mac.address.clone();
    let (port, open) = sender_session(&clock, true);
    let from = sender.session();
    let sent_at = clock.now();
    let offline = recipient.start(&central, None).await;
    assert_eq!(offline.system.close().await, CloseReport::Closed);

    // Act 1: the message leaves on its mark and Central accepts it.
    let mut mac_a = sender.start(&central, Some(port.clone())).await;
    let mark = send(&mac_a, &from, request(0xd110), &to).await;
    to_flush_wake(&clock, &mut mac_a, &sender.mac.address.machine_id, mark).await;
    let accepted = flush_where(&mut mac_a.events, |report| !report.answered.is_empty()).await;
    let first_message = queued_message(&accepted, &request(0xd110));
    let first_entry = entries_by_next_mark(&clock, &mut mac_a, &port, 1).await;
    assert_eq!(mac_a.system.close().await, CloseReport::Closed);

    // Act 2: ten minutes on, a second message leaves while the recipient is still offline.
    clock.advance(10 * MINUTE).unwrap();
    let mut mac_a = sender.start(&central, Some(port.clone())).await;
    let mark = send(&mac_a, &from, request(0xd111), &to).await;
    to_flush_wake(&clock, &mut mac_a, &sender.mac.address.machine_id, mark).await;
    let later = flush_where(&mut mac_a.events, |report| !report.answered.is_empty()).await;
    let second_message = queued_message(&later, &request(0xd111));
    let second_entry = entries_by_next_mark(&clock, &mut mac_a, &port, 2).await;
    assert_eq!(mac_a.system.close().await, CloseReport::Closed);

    // Act 3: sixteen minutes after the first send the recipient comes back.
    move_clock(
        &clock,
        clock.wall_deadline(SyncTime::from_unix_millis(
            sent_at.unix_millis() + 16 * 60_000,
        )),
    );
    let mac_b = recipient.start(&central, None).await;
    let mut inbox = InboxStore::new(
        MachineLocalStore::open(&recipient.mac.root().join(MACHINE_LOCAL_DATABASE))
            .await
            .unwrap(),
    );
    let kept = loop {
        let rows = inbox.scan_direct_handoffs().await.unwrap();
        if rows.healthy.len() == 2 {
            break rows;
        }
        tokio::task::yield_now().await;
    };
    assert_eq!(mac_b.system.close().await, CloseReport::Closed);

    // Act 4: Central's notice mark passes on its own five-minute grid; then the sender's Mac
    // returns, sends one more accepted and one refused message, and its session opens only once
    // both the still-waiting notice and the new answers have settled.
    clock.advance(5 * MINUTE).unwrap();
    open.store(false, Ordering::SeqCst);
    let mut mac_a = sender.start(&central, Some(port.clone())).await;
    let unknown = SessionRef {
        machine_id: "019f0000-0000-7000-8000-00000000d1ff".parse().unwrap(),
        session_id: to.session_id.clone(),
    };
    let mark = send(&mac_a, &from, request(0xd112), &to).await;
    send(&mac_a, &from, request(0xd113), &unknown).await;
    let told = flush_where(&mut mac_a.events, |report| {
        report
            .sender_notices
            .iter()
            .any(|applied| applied.notice.message_id == first_message)
    })
    .await;
    to_flush_wake(&clock, &mut mac_a, &sender.mac.address.machine_id, mark).await;
    flush_where(&mut mac_a.events, |report| report.answered.len() == 2).await;
    open.store(true, Ordering::SeqCst);
    let entries = entries_by_next_mark(&clock, &mut mac_a, &port, 3).await;

    // Assert
    let one = "Outbox outcomes: 1 accepted.".to_owned();
    assert_eq!(first_entry, vec![one.clone()]);
    assert_eq!(second_entry, vec![one.clone(), one]);
    let kept: std::collections::BTreeSet<_> =
        kept.healthy.iter().map(|row| &row.message_id).collect();
    assert_eq!(
        kept,
        [&first_message, &second_message].into_iter().collect(),
        "Central keeps offering a message after its fifteen minutes"
    );
    let [notice] = told.sender_notices.as_slice() else {
        panic!("one notice, only for the first message: {told:?}")
    };
    let workspace_model::central_mail::MessageOutcome::StillWaiting { cutoff, .. } =
        notice.notice.outcome
    else {
        panic!("the message has not ended: {notice:?}")
    };
    assert!(
        (WEEK_MS..WEEK_MS + 60_000).contains(&(cutoff.timestamp_millis() - sent_at.unix_millis())),
        "the message waits seven days from its send: {cutoff}"
    );
    // The reason depends on whether the notice or the recipient came first; both are true.
    assert!(
        entries[2].starts_with(&format!(
            "Outbox outcomes: 1 accepted; delivery {}: still waiting (trying until {}); ",
            request(0xd110),
            cutoff.format("%Y-%m-%d %H:%M UTC")
        )),
        "{}",
        entries[2]
    );
    assert!(
        entries[2].ends_with(&format!(
            "; refused {}: the recipient session is unknown.",
            request(0xd113)
        )),
        "{}",
        entries[2]
    );
    assert_no_further_entry(&clock, &mut mac_a, &port, 3).await;
    assert_eq!(mac_a.system.close().await, CloseReport::Closed);
    central.close().await.unwrap();
}

/// Central's five-minute due grid, in milliseconds.
const DUE_GRID_MS: i64 = 5 * 60_000;
/// How long Central keeps offering a direct message, in milliseconds (R10).
const WEEK_MS: i64 = 7 * 24 * 60 * 60_000;

#[tokio::test]
async fn v3_r10_an_online_sender_is_told_once_after_fifteen_minutes_that_a_message_waits() {
    // Arrange: the recipient's Mac registers its session, then stays offline. The sender sends
    // at twenty seconds past a minute, two minutes after a grid mark, so its fifteen minutes
    // (sent_at + 15m) end between grid marks.
    let clock = Arc::new(ManualClock::new(EPOCH.parse().unwrap()));
    let central = start_machine_link_fixture(clock.clone()).await.unwrap();
    let mut sender = enroll(&central, "v3-r10-online-sender", request(0xd141)).await;
    let mut recipient = enroll(&central, "v3-r10-online-recipient", request(0xd142)).await;
    let to = recipient.mac.address.clone();
    let (port, _open) = sender_session(&clock, true);
    let from = sender.session();
    let offline = recipient.start(&central, None).await;
    assert_eq!(offline.system.close().await, CloseReport::Closed);
    let mut mac_a = sender.start(&central, Some(port.clone())).await;
    let grid = (clock.now().unix_millis() / DUE_GRID_MS + 1) * DUE_GRID_MS;
    let send_at = SyncTime::from_unix_millis(grid + 2 * 60_000 + 20_000);
    advance_quietly(
        &clock,
        &mut [&mut mac_a.driver_waits],
        clock.wall_deadline(send_at),
    )
    .await;

    // Act 1: the message leaves on its mark and Central accepts it.
    let sent_at = clock.now().unix_millis();
    let mark = send(&mac_a, &from, request(0xd140), &to).await;
    to_flush_wake(&clock, &mut mac_a, &sender.mac.address.machine_id, mark).await;
    let accepted = flush_where(&mut mac_a.events, |report| !report.answered.is_empty()).await;
    let waiting = queued_message(&accepted, &request(0xd140));
    let first_entry = entries_by_next_mark(&clock, &mut mac_a, &port, 1).await;

    // Act 2: the sender stays online and moves one minute mark at a time, its bearer renewed
    // each minute as sign-in would, up to and exactly onto Central's notice mark.
    // Central's due grid (`message_deadline.rs`) fires on the first five-minute grid
    // mark at or after `sent_at + 15m`. The clock then stays on that mark until the sender is
    // told: a notice due any later could never arrive, so no jump can hide a late one.
    let fifteen_minutes = sent_at + 15 * 60_000;
    let notice_mark = (fifteen_minutes + DUE_GRID_MS - 1).div_euclid(DUE_GRID_MS) * DUE_GRID_MS;
    while clock.now().unix_millis() < notice_mark {
        let next = next_mark_after(clock.now());
        sender
            .refresh
            .as_ref()
            .unwrap()
            .renew(grant_for_enrollment(&central, &sender.machine, sender.enrollment).await);
        advance_quietly(
            &clock,
            &mut [&mut mac_a.driver_waits],
            clock.wall_deadline(next),
        )
        .await;
    }
    let on_grid = clock.now().unix_millis();
    let notice = flush_where(&mut mac_a.events, |report| {
        report
            .sender_notices
            .iter()
            .any(|applied| applied.notice.message_id == waiting)
    })
    .await;
    let told_at = clock.now().unix_millis();
    let told = notice
        .sender_notices
        .into_iter()
        .find(|applied| applied.notice.message_id == waiting)
        .unwrap();
    sender
        .refresh
        .as_ref()
        .unwrap()
        .renew(grant_for_enrollment(&central, &sender.machine, sender.enrollment).await);
    let entries = entries_by_next_mark(&clock, &mut mac_a, &port, 2).await;

    // Assert: Central told the sender on its grid mark, neither earlier nor later, and the
    // clock still stood on that mark.
    assert!(
        notice_mark > fifteen_minutes,
        "the fifteen minutes end between grid marks"
    );
    assert_eq!(on_grid, notice_mark, "the walk stopped on the grid mark");
    assert_eq!(
        told_at, notice_mark,
        "the sender was told with the clock on the grid mark"
    );
    assert_eq!(
        told.notice.reported_at.timestamp_millis(),
        notice_mark,
        "Central told the sender at its grid mark (fifteen minutes end at {fifteen_minutes})"
    );
    let workspace_model::central_mail::MessageOutcome::StillWaiting {
        arrived_at: None,
        cutoff,
    } = told.notice.outcome
    else {
        panic!("the offline Mac has not taken the message: {told:?}")
    };
    assert_eq!(cutoff.timestamp_millis(), sent_at + WEEK_MS);
    assert_eq!(first_entry, vec!["Outbox outcomes: 1 accepted.".to_owned()]);
    assert_eq!(
        entries[1],
        format!(
            "Outbox outcomes: 0 accepted; delivery {}: still waiting (trying until {}); its Mac is away.",
            request(0xd140),
            cutoff.format("%Y-%m-%d %H:%M UTC")
        )
    );
    assert_no_further_entry(&clock, &mut mac_a, &port, 2).await;
    assert_eq!(mac_a.system.close().await, CloseReport::Closed);
    central.close().await.unwrap();
}
