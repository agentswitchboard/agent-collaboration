#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]

use super::*;
use central_link_protocol::schedule_rpc::start_schedule_run_envelope;

const ORGANIZATION: &str = "019a0000-0000-7000-8000-000000000001";
const MACHINE: &str = "019a0000-0000-7000-8000-000000000002";
const OTHER_MACHINE: &str = "019a0000-0000-7000-8000-000000000003";
const RUN: &str = "019a0000-0000-7000-8000-000000000004";
const SCHEDULE: &str = "019a0000-0000-7000-8000-000000000005";

#[tokio::test]
async fn only_the_addressed_mac_gets_the_start_and_correlated_receipt() {
    let this_mac = ScheduleRunTarget {
        organization_id: ORGANIZATION.to_owned().try_into().unwrap(),
        machine_id: MACHINE.parse().unwrap(),
    };
    let start = StartScheduleRun {
        run_id: RUN.to_owned().try_into().unwrap(),
        schedule_id: SCHEDULE.parse().unwrap(),
        attempt: 1.try_into().unwrap(),
        due_at: "2026-12-03T17:00:00Z".parse().unwrap(),
        machine_id: this_mac.machine_id.clone(),
        session_id: "schedule-target".parse().unwrap(),
        frozen_instruction: "scheduled prompt".to_owned().try_into().unwrap(),
        open_if_unloaded: Default::default(),
        run_timeout_seconds: Default::default(),
    };
    let mut envelope = start_schedule_run_envelope(this_mac.organization_id.clone(), start.clone());
    envelope.body.machine_id = OTHER_MACHINE.parse().unwrap();
    assert_eq!(
        validate_start(&this_mac, MacCall::StartScheduleRun(envelope.clone())).await,
        Err(LinkCallRefusal::WrongTarget),
    );
    envelope.body.machine_id = this_mac.machine_id.clone();
    let (checked, receipt) = validate_start(&this_mac, MacCall::StartScheduleRun(envelope))
        .await
        .unwrap();
    assert_eq!(checked, start);
    assert!(matches!(receipt, MacCallReply::StartScheduleRun(reply)
        if reply.target == this_mac && reply.body.run_id == start.run_id && reply.body.attempt == start.attempt));
}

#[test]
fn retries_a_temporary_loss_and_stops_on_every_checked_report_disposition() {
    use central_link_protocol::schedule_rpc::{ScheduleRunReportKind, ScheduleRunReportReply};
    assert!(retry_report(CentralWorkOutcome::AnswerLost(
        CallEnding::TransportLost
    )));
    assert!(retry_report(CentralWorkOutcome::NotReached(
        CallNotReached::Ended(CallEnding::Deadline)
    )));
    assert!(!retry_report(CentralWorkOutcome::RefusedByCentral(
        LinkCallRefusal::NotPermitted
    )));
    for result in [
        ScheduleRunReportResult::Recorded {},
        ScheduleRunReportResult::AlreadyRecorded {},
        ScheduleRunReportResult::StaleAttempt {},
        ScheduleRunReportResult::UnknownRun {},
    ] {
        assert!(!retry_report(CentralWorkOutcome::Answered(
            ScheduleRunReportReply {
                run_id: RUN.to_owned().try_into().unwrap(),
                attempt: StartAttempt::AT_MARK,
                report_kind: ScheduleRunReportKind::TurnAccepted,
                result,
            }
        )));
    }
}

fn scheduled_start(ordinal: u16) -> StartScheduleRun {
    StartScheduleRun {
        run_id: format!("019a0000-0000-7000-8000-00000000{ordinal:04x}")
            .try_into()
            .unwrap(),
        schedule_id: "019a0000-0000-7000-8000-000000000004".parse().unwrap(),
        attempt: StartAttempt::AT_MARK,
        due_at: "2026-12-03T17:00:00Z".parse().unwrap(),
        machine_id: MACHINE.parse().unwrap(),
        session_id: "schedule-target".parse().unwrap(),
        frozen_instruction: "scheduled prompt".to_owned().try_into().unwrap(),
        open_if_unloaded: Default::default(),
        run_timeout_seconds: 1.try_into().unwrap(),
    }
}

struct SilentExecutor(std::sync::atomic::AtomicUsize);

impl ScheduleRunExecutionPort for SilentExecutor {
    fn execute<'run>(
        &'run self,
        start: StartScheduleRun,
        reporter: &'run dyn ScheduleRunReporter,
    ) -> ScheduleRunFuture<'run> {
        Box::pin(async move {
            self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            reporter
                .report(ScheduleRunOutcome::TurnAccepted {
                    accepted_at: start.due_at,
                })
                .await;
            std::future::pending().await
        })
    }
}

struct Outbound;

impl ScheduleRunReporter for Outbound {
    fn report(&self, _: ScheduleRunOutcome) -> ScheduleRunFuture<'_> {
        Box::pin(std::future::ready(()))
    }
}

#[test]
fn duplicate_offers_replay_the_accepted_outcome_without_executing_twice() {
    use std::future::Future;
    use std::task::{Context, Poll, Waker};
    let start = scheduled_start(31);
    let executor = SilentExecutor(0.into());
    let clock = router_clock::ManualClock::new(start.due_at);
    let book = Mutex::new(AttemptBook::default());
    assert!(matches!(
        lock(&book).admit(&start, clock.monotonic_now()),
        StartAdmission::Execute
    ));
    lock(&book).begin(&start, clock.monotonic_now());
    let mut running = std::pin::pin!(execute_attempt(
        &executor,
        start.clone(),
        &Outbound,
        &clock,
        &book
    ));
    let mut cx = Context::from_waker(Waker::noop());
    assert!(running.as_mut().poll(&mut cx).is_pending());
    let expected = [ScheduleRunOutcome::TurnAccepted {
        accepted_at: start.due_at,
    }];
    assert!(
        matches!(lock(&book).admit(&start, clock.monotonic_now()), StartAdmission::Replay(replayed) if replayed == expected)
    );

    clock.advance(Duration::from_secs(1)).unwrap();
    assert_eq!(running.as_mut().poll(&mut cx), Poll::Ready(()));
    assert!(
        matches!(lock(&book).admit(&start, clock.monotonic_now()), StartAdmission::Replay(replayed) if replayed == expected)
    );
    assert_eq!(executor.0.load(std::sync::atomic::Ordering::Relaxed), 1);
}

#[test]
fn eight_silent_accepted_turns_release_observation_slots_at_their_frozen_timeout() {
    use futures_util::Stream;
    use std::{
        pin::pin,
        sync::atomic::{AtomicBool, Ordering},
        task::{Context, Poll, Wake, Waker},
    };
    struct FlagWaker(AtomicBool);
    impl Wake for FlagWaker {
        fn wake(self: Arc<Self>) {
            self.0.store(true, Ordering::SeqCst);
        }
        fn wake_by_ref(self: &Arc<Self>) {
            self.0.store(true, Ordering::SeqCst);
        }
    }
    let clock = router_clock::ManualClock::new(scheduled_start(31).due_at);
    let book = Mutex::new(AttemptBook::default());
    let executor = SilentExecutor(0.into());
    let jobs = FuturesUnordered::new();
    for ordinal in 0..8 {
        let start = scheduled_start(ordinal);
        assert!(matches!(
            lock(&book).admit(&start, clock.monotonic_now()),
            StartAdmission::Execute
        ));
        lock(&book).begin(&start, clock.monotonic_now());
        jobs.push(execute_attempt(&executor, start, &Outbound, &clock, &book));
    }
    let mut jobs = pin!(jobs);
    let flag = Arc::new(FlagWaker(AtomicBool::new(false)));
    let waker = Waker::from(flag.clone());
    let mut cx = Context::from_waker(&waker);
    let later = scheduled_start(8);
    loop {
        flag.0.store(false, Ordering::SeqCst);
        assert!(jobs.as_mut().poll_next(&mut cx).is_pending());
        if !flag.0.load(Ordering::SeqCst) {
            break;
        }
    }
    assert_eq!(executor.0.load(Ordering::Relaxed), 8);
    assert!(matches!(
        lock(&book).admit(&later, clock.monotonic_now()),
        StartAdmission::Full
    ));

    clock.advance(Duration::from_secs(1)).unwrap();
    for _ in 0..8 {
        assert_eq!(jobs.as_mut().poll_next(&mut cx), Poll::Ready(Some(())));
    }
    assert!(matches!(
        lock(&book).admit(&later, clock.monotonic_now()),
        StartAdmission::Execute
    ));
    lock(&book).begin(&later, clock.monotonic_now());
    jobs.push(execute_attempt(&executor, later, &Outbound, &clock, &book));
    loop {
        flag.0.store(false, Ordering::SeqCst);
        assert!(jobs.as_mut().poll_next(&mut cx).is_pending());
        if !flag.0.load(Ordering::SeqCst) {
            break;
        }
    }
    assert_eq!(executor.0.load(Ordering::Relaxed), 9);
}
