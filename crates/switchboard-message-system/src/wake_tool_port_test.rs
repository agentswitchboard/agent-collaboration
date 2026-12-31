#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]

use std::{collections::VecDeque, future::pending, sync::Mutex, task::Poll};

use router_clock::{ClockNow as _, ManualClock};
use runtime_primitives::SyncTime;
use switchboard_coordination_ports::wake_tools::{
    FirstFireCursor, OperationId, SessionRef, WakeId,
};
use workspace_model::s4a_wake_wire::{
    WakeErrorClass, WakeErrorCode, WakeErrorStage, WakeNextAction,
};

use super::*;
use crate::{CallEnding, CallNotReached};

const ORG: &str = "019f0000-0000-7000-8000-000000001001";
const MACHINE: &str = "019f0000-0000-7000-8000-000000001002";
const CENTRAL_SESSION: &str = "019f0000-0000-7000-8000-000000001003";
const OPERATION: &str = "019f0000-0000-7000-8000-000000001004";
const WAKE: &str = "019f0000-0000-7000-8000-000000001005";
const OCCURRENCE: &str = "019f0000-0000-7000-8000-000000001006";

struct IssuedProof;

impl LocalSessionProofProvider for IssuedProof {
    fn proof_for<'call>(
        &'call self,
        caller: &'call AdmittedLocalSession,
    ) -> WakeOperationFuture<'call, Option<LocalSessionCentralProof>> {
        assert_eq!(caller.address(), session().address());
        Box::pin(async {
            Ok(Some(LocalSessionCentralProof {
                organization_id: organization(),
                central_session_id: CENTRAL_SESSION.parse().unwrap(),
                secret: SessionSecret::from_bytes(&[12; 32]),
            }))
        })
    }
}

struct DelayedProof(Arc<ManualClock>);

impl LocalSessionProofProvider for DelayedProof {
    fn proof_for<'call>(
        &'call self,
        caller: &'call AdmittedLocalSession,
    ) -> WakeOperationFuture<'call, Option<LocalSessionCentralProof>> {
        Box::pin(async move {
            self.0.advance(Duration::from_micros(400)).unwrap();
            IssuedProof.proof_for(caller).await
        })
    }
}

type CommandCall = (
    OrganizationId,
    WakeSessionCall<SessionSecret, WakeOperation>,
    ClockInstant,
);
type WaitCall = (
    OrganizationId,
    WakeSessionCall<SessionSecret, WaitFirstFireSessionInput>,
    ClockInstant,
);

#[derive(Default)]
struct Script {
    changes: crate::machine_change_notice_driver::MachineChangeNoticePort,
    commands: Mutex<VecDeque<CentralWorkOutcome<WakeCommandReply>>>,
    observed_commands: Mutex<Vec<CommandCall>>,
    waits: Mutex<VecDeque<FirstFireResult>>,
    observed_waits: Mutex<Vec<WaitCall>>,
    hold_next_wait_reply: Mutex<Option<tokio::sync::oneshot::Receiver<()>>>,
}

impl WakeWorkLink for Arc<Script> {
    fn subscribe(
        &self,
    ) -> (
        crate::machine_change_notice_driver::WakePushWake,
        Option<crate::RegisteredLinkWatcher>,
    ) {
        (self.changes.wake_changes(), None)
    }
    fn is_connected(&self) -> bool {
        true
    }

    fn command(
        &self,
        organization: OrganizationId,
        call: WakeSessionCall<SessionSecret, WakeOperation>,
        deadline: ClockInstant,
    ) -> WorkCall<'_, WakeCommandReply> {
        self.observed_commands
            .lock()
            .unwrap()
            .push((organization, call, deadline));
        Box::pin(std::future::ready(
            self.commands.lock().unwrap().pop_front().unwrap(),
        ))
    }

    fn observe(
        &self,
        organization: OrganizationId,
        call: WakeSessionCall<SessionSecret, WaitFirstFireSessionInput>,
        deadline: ClockInstant,
    ) -> WorkCall<'_, FirstFireReply> {
        let input = call.input.clone();
        self.observed_waits
            .lock()
            .unwrap()
            .push((organization, call, deadline));
        let result = self.waits.lock().unwrap().pop_front();
        let held = self.hold_next_wait_reply.lock().unwrap().take();
        Box::pin(async move {
            if let Some(release) = held {
                assert!(release.await.is_ok());
            }
            match result {
                Some(result) => CentralWorkOutcome::Answered(FirstFireReply {
                    wait_id: input.wait_id,
                    wake_id: input.wake_id,
                    after_cursor: input.after_cursor,
                    result,
                }),
                None => pending().await,
            }
        })
    }
}

fn fixture() -> (WakeCoordinator, Arc<Script>, Arc<ManualClock>) {
    let link = Arc::new(Script::default());
    let clock =
        Arc::new(ManualClock::starting_at(SyncTime::from_unix_millis(1_763_380_800_000)).unwrap());
    let coordinator =
        WakeCoordinator::with_link(Box::new(link.clone()), Arc::new(IssuedProof), clock.clone());
    (coordinator, link, clock)
}

fn session() -> AdmittedLocalSession {
    AdmittedLocalSession::admitted_by_local_session_directory(SessionRef {
        machine_id: MACHINE.parse().unwrap(),
        session_id: "wake-tool-caller".parse().unwrap(),
    })
}

fn organization() -> OrganizationId {
    ORG.to_owned().try_into().unwrap()
}

fn poll_once<T>(future: &mut WakeOperationFuture<'_, T>) -> Poll<Result<T, WakeToolRefusal>> {
    future
        .as_mut()
        .poll(&mut std::task::Context::from_waker(std::task::Waker::noop()))
}

fn operation_id() -> OperationId {
    OPERATION.to_owned().try_into().unwrap()
}

fn wake_id() -> WakeId {
    WAKE.parse().unwrap()
}

fn list() -> WakeOperation {
    WakeOperation::List {
        state: None,
        target: None,
        limit: Default::default(),
        after_wake_id: None,
    }
}

fn wait_for(seconds: u16) -> FirstFireWait {
    FirstFireWait {
        wait_id: operation_id(),
        wake_id: wake_id(),
        timeout: seconds.try_into().unwrap(),
        after_cursor: None,
    }
}

fn cursor(value: &str) -> FirstFireCursor {
    value.to_owned().try_into().unwrap()
}

#[tokio::test]
async fn run_uses_the_admitted_sessions_typed_call_and_preserves_central_outcomes() {
    let (coordinator, link, clock) = fixture();
    let caller = session();
    let listed = WakeAnswer::Listed {
        limit: Default::default(),
        after_wake_id: None,
        wakes: Vec::new(),
        next_after_wake_id: None,
    };
    let unavailable = workspace_model::s4a_wake_wire::WakeOperationError::about(
        &list(),
        WakeErrorCode::CentralUnavailable,
        WakeErrorStage::Link,
        WakeErrorClass::BrieflyUnavailable {},
        WakeNextAction::RetryRequest,
    )
    .unwrap();
    let write = WakeOperation::Cancel {
        operation_id: operation_id(),
        wake_id: wake_id(),
        expected_change_id: None,
    };
    let deadline = clock.monotonic_now().after(WAKE_COMMAND_BUDGET);
    let cases = [
        (
            list(),
            CentralWorkOutcome::Answered(WakeCommandReply {
                subject: list().subject(),
                result: WakeResult::Answered(listed.clone()),
            }),
            Ok(listed),
        ),
        (
            list(),
            CentralWorkOutcome::Answered(WakeCommandReply {
                subject: list().subject(),
                result: WakeResult::Failed(unavailable.clone()),
            }),
            Err(WakeToolRefusal::Operation(Box::new(unavailable))),
        ),
        (
            list(),
            CentralWorkOutcome::RefusedByCentral(LinkCallRefusal::SessionProofNotAccepted),
            Err(WakeToolRefusal::InvalidCaller),
        ),
        (
            list(),
            CentralWorkOutcome::RefusedByCentral(LinkCallRefusal::CentralFault),
            Err(WakeToolRefusal::TransportUnavailable),
        ),
        (
            list(),
            CentralWorkOutcome::NotReached(CallNotReached::LaneFull),
            Err(WakeToolRefusal::CentralBusy),
        ),
        (
            list(),
            CentralWorkOutcome::NotReached(CallNotReached::WaitLineDeadline),
            Err(WakeToolRefusal::WaitLineDeadline),
        ),
        (
            list(),
            CentralWorkOutcome::AnswerLost(CallEnding::TransportLost),
            Err(WakeToolRefusal::AnswerLost(LostAnswer::Read {})),
        ),
        (
            write,
            CentralWorkOutcome::AnswerLost(CallEnding::TransportLost),
            Err(WakeToolRefusal::AnswerLost(LostAnswer::Write {
                operation_id: operation_id(),
            })),
        ),
    ];

    for (operation, reply, expected) in cases {
        link.commands.lock().unwrap().push_back(reply);
        assert_eq!(coordinator.run(&caller, operation.clone()).await, expected);
        let (target, call, sent_by) = link.observed_commands.lock().unwrap().pop().unwrap();
        assert_eq!(target, organization());
        assert_eq!(
            call.session_id,
            CENTRAL_SESSION.parse::<CentralSessionId>().unwrap()
        );
        assert!(call.secret == SessionSecret::from_bytes(&[12; 32]));
        assert_eq!(call.input, operation);
        assert_eq!(sent_by, deadline);
    }
}

#[tokio::test]
async fn an_unregistered_session_cannot_submit_a_wake_call() {
    let (mut coordinator, link, _) = fixture();
    coordinator.proof_provider = Arc::new(UnregisteredSessionProofProvider);
    assert_eq!(
        coordinator.run(&session(), list()).await,
        Err(WakeToolRefusal::SessionNotAdmitted)
    );
    assert!(link.observed_commands.lock().unwrap().is_empty());
}

#[tokio::test]
async fn first_fire_requires_matching_push_and_continues_from_centrals_cursor() {
    let (coordinator, link, clock) = fixture();
    let caller = session();
    let next = cursor("first-observation");
    let fired = FirstFireAnswer::Fired {
        occurrence_id: OCCURRENCE.to_owned().try_into().unwrap(),
        due_at: clock.utc_now(),
        fired_at: clock.utc_now(),
    };
    link.waits.lock().unwrap().extend([
        FirstFireResult::Answered(FirstFireAnswer::TimedOut {
            cursor: next.clone(),
        }),
        FirstFireResult::Answered(fired.clone()),
    ]);
    let first = cursor("resume-point");
    let mut wait = coordinator.wait_first_fire(
        &caller,
        FirstFireWait {
            after_cursor: Some(first.clone()),
            ..wait_for(900)
        },
    );
    assert!(poll_once(&mut wait).is_pending());
    clock.advance(Duration::from_secs(599)).unwrap();
    assert!(poll_once(&mut wait).is_pending());
    assert_eq!(link.observed_waits.lock().unwrap().len(), 1);
    clock.advance(Duration::from_secs(1)).unwrap();
    link.changes.wake_changed(OCCURRENCE.parse().unwrap());
    assert!(poll_once(&mut wait).is_pending());
    assert_eq!(link.observed_waits.lock().unwrap().len(), 1);
    link.changes.wake_changed(wake_id());
    assert_eq!(poll_once(&mut wait), Poll::Ready(Ok(fired)));

    let observed = link.observed_waits.lock().unwrap();
    assert_eq!(observed.len(), 2);
    assert_eq!(observed[0].1.input.after_cursor.as_ref(), Some(&first));
    assert_eq!(observed[1].1.input.after_cursor.as_ref(), Some(&next));
    for (index, (target, call, deadline)) in observed.iter().enumerate() {
        assert_eq!(target, &organization());
        assert_eq!(
            call.session_id,
            CENTRAL_SESSION.parse::<CentralSessionId>().unwrap()
        );
        assert_eq!(call.input.wait_id, operation_id());
        assert_eq!(call.input.wake_id, wake_id());
        assert_eq!(call.input.timeout_seconds.get(), 900);
        assert_eq!(
            *deadline,
            ClockInstant::ZERO.after(Duration::from_secs(if index == 0 { 25 } else { 625 }))
        );
    }
}

#[test]
fn a_wait_still_pending_at_the_final_poll_returns_the_final_cursor() {
    let end = FirstFireAnswer::TimedOut {
        cursor: cursor("last-observation"),
    };
    assert_final_interval_answer(
        1_763_380_803_000,
        end.clone(),
        Ok(end),
        Duration::from_secs(1),
    );
}

#[test]
fn zero_rtt_keeps_cursor_precision_with_either_clock_offset() {
    for central_start_ms in [1_763_380_803_000, 1_763_380_797_000] {
        let on_boundary = fired_at(central_start_ms + 2_000);
        assert_final_interval_answer(
            central_start_ms,
            on_boundary.clone(),
            Ok(on_boundary),
            Duration::from_secs(1),
        );
        assert_final_interval_answer(
            central_start_ms,
            fired_at(central_start_ms + 2_001),
            Err(WakeToolRefusal::AnswerLost(LostAnswer::Read {})),
            Duration::from_millis(1_001),
        );
        assert_final_interval_answer(
            central_start_ms,
            fired_at(central_start_ms + 2_002),
            Ok(FirstFireAnswer::TimedOut {
                cursor: cursor(&format!("obs-{central_start_ms}")),
            }),
            Duration::from_millis(1_002),
        );
    }
}

#[test]
fn fractional_millisecond_cursor_does_not_confirm_timeout_for_an_uncertain_fire() {
    for fired_ms in [2_000, 2_001] {
        let (mut coordinator, link, clock) = fixture();
        coordinator.proof_provider = Arc::new(DelayedProof(clock.clone()));
        let start_ms = clock.utc_now().timestamp_millis();
        let first_cursor = cursor(&format!("obs-{start_ms}"));
        link.waits
            .lock()
            .unwrap()
            .push_back(FirstFireResult::Answered(FirstFireAnswer::TimedOut {
                cursor: first_cursor.clone(),
            }));
        let (first_reply, held) = tokio::sync::oneshot::channel();
        *link.hold_next_wait_reply.lock().unwrap() = Some(held);
        let caller = session();
        let mut wait = coordinator.wait_first_fire(&caller, wait_for(2));
        assert!(poll_once(&mut wait).is_pending());
        let call_started = clock.monotonic_now();
        assert_eq!(
            call_started,
            ClockInstant::ZERO.after(Duration::from_micros(400))
        );

        // The sample at +800 us still encodes the starting millisecond.
        clock.advance(Duration::from_micros(400)).unwrap();
        assert_eq!(clock.utc_now().timestamp_millis(), start_ms);
        let cutoff = estimate_central_cutoff(
            &first_cursor,
            call_started,
            clock.monotonic_now(),
            ClockInstant::ZERO.after(Duration::from_secs(2)),
        )
        .unwrap();
        assert_eq!(
            cutoff.earliest.timestamp_micros(),
            start_ms * 1_000 + 1_999_200
        );
        assert_eq!(
            cutoff.latest.timestamp_micros(),
            start_ms * 1_000 + 2_000_600
        );
        first_reply.send(()).unwrap();
        assert!(poll_once(&mut wait).is_pending());

        link.waits
            .lock()
            .unwrap()
            .push_back(FirstFireResult::Answered(fired_at(start_ms + fired_ms)));
        let elapsed_at_fire = Duration::from_millis(u64::try_from(fired_ms).unwrap());
        clock
            .advance(elapsed_at_fire - Duration::from_micros(800))
            .unwrap();
        let expected = if fired_ms == 2_000 {
            Err(WakeToolRefusal::AnswerLost(LostAnswer::Read {}))
        } else {
            Ok(FirstFireAnswer::TimedOut {
                cursor: first_cursor,
            })
        };
        assert_eq!(
            poll_once(&mut wait),
            Poll::Ready(expected),
            "fire at +{fired_ms} ms"
        );
    }
}

enum ExpectedFire {
    Fired,
    TimedOut,
    Uncertain,
}

#[test]
fn forward_asymmetric_latency_distinguishes_the_three_cutoff_regions() {
    // A sample at +900 ms and receipt at +1,000 ms bound the cutoff to [1,900, 2,901].
    assert_asymmetric_cutoff(900, 1_800, ExpectedFire::Fired);
    assert_asymmetric_cutoff(900, 2_200, ExpectedFire::Uncertain);
    assert_asymmetric_cutoff(900, 3_000, ExpectedFire::TimedOut);
}

#[test]
fn reverse_asymmetric_latency_distinguishes_the_three_cutoff_regions() {
    // A sample at +100 ms and receipt at +1,000 ms bound the cutoff to [1,100, 2,101].
    assert_asymmetric_cutoff(100, 1_000, ExpectedFire::Fired);
    assert_asymmetric_cutoff(100, 1_800, ExpectedFire::Uncertain);
    assert_asymmetric_cutoff(100, 2_200, ExpectedFire::TimedOut);
}

fn assert_asymmetric_cutoff(observed_ms: u16, fired_ms: u16, expected: ExpectedFire) {
    let (coordinator, link, clock) = fixture();
    let caller = session();
    let central_start_ms = 1_763_380_803_000;
    let first_cursor = cursor(&format!(
        "obs-{}",
        central_start_ms + i64::from(observed_ms)
    ));
    link.waits
        .lock()
        .unwrap()
        .push_back(FirstFireResult::Answered(FirstFireAnswer::TimedOut {
            cursor: first_cursor.clone(),
        }));
    let (first_reply, held) = tokio::sync::oneshot::channel();
    *link.hold_next_wait_reply.lock().unwrap() = Some(held);
    let mut wait = coordinator.wait_first_fire(&caller, wait_for(2));
    assert!(poll_once(&mut wait).is_pending());
    assert_eq!(link.observed_waits.lock().unwrap().len(), 1);

    clock.advance(Duration::from_secs(1)).unwrap();
    first_reply.send(()).unwrap();
    assert!(poll_once(&mut wait).is_pending());

    let fired = fired_at(central_start_ms + i64::from(fired_ms));
    link.waits
        .lock()
        .unwrap()
        .push_back(FirstFireResult::Answered(fired.clone()));
    let (final_reply, held) = tokio::sync::oneshot::channel();
    *link.hold_next_wait_reply.lock().unwrap() = Some(held);
    clock.advance(Duration::from_secs(1)).unwrap();
    assert!(poll_once(&mut wait).is_pending());
    assert_eq!(link.observed_waits.lock().unwrap().len(), 2);
    clock
        .advance(Duration::from_millis(u64::from(
            fired_ms.saturating_sub(2_000),
        )))
        .unwrap();
    final_reply.send(()).unwrap();

    let expected = match expected {
        ExpectedFire::Fired => Ok(fired),
        ExpectedFire::TimedOut => Ok(FirstFireAnswer::TimedOut {
            cursor: first_cursor,
        }),
        ExpectedFire::Uncertain => Err(WakeToolRefusal::AnswerLost(LostAnswer::Read {})),
    };
    assert_eq!(
        poll_once(&mut wait),
        Poll::Ready(expected),
        "sampled at {observed_ms} ms, fired at {fired_ms} ms"
    );
}

fn fired_at(millis: i64) -> FirstFireAnswer {
    let fired_at = Timestamp::from_timestamp_millis(millis).unwrap();
    FirstFireAnswer::Fired {
        occurrence_id: OCCURRENCE.to_owned().try_into().unwrap(),
        due_at: fired_at,
        fired_at,
    }
}

fn assert_final_interval_answer(
    central_start_ms: i64,
    final_reply: FirstFireAnswer,
    expected: Result<FirstFireAnswer, WakeToolRefusal>,
    elapsed_before_final_poll: Duration,
) {
    let (coordinator, link, clock) = fixture();
    let caller = session();
    let first_cursor = cursor(&format!("obs-{central_start_ms}"));
    link.waits
        .lock()
        .unwrap()
        .push_back(FirstFireResult::Answered(FirstFireAnswer::TimedOut {
            cursor: first_cursor.clone(),
        }));
    let mut wait = coordinator.wait_first_fire(&caller, wait_for(2));
    assert!(poll_once(&mut wait).is_pending());
    clock.advance(Duration::from_secs(1)).unwrap();
    assert!(poll_once(&mut wait).is_pending());
    link.waits
        .lock()
        .unwrap()
        .push_back(FirstFireResult::Answered(final_reply));
    clock.advance(elapsed_before_final_poll).unwrap();
    assert_eq!(poll_once(&mut wait), Poll::Ready(expected));
    let calls = link.observed_waits.lock().unwrap();
    let [_, (_, final_call, deadline)] = calls.as_slice() else {
        panic!("expected an initial and final observation");
    };
    assert_eq!(final_call.input.after_cursor, Some(first_cursor));
    assert_eq!(*deadline, clock.monotonic_now().after(WAKE_COMMAND_BUDGET));
}

#[tokio::test]
async fn a_seventeenth_wait_is_refused_and_cancellation_releases_a_slot() {
    let (coordinator, link, _) = fixture();
    let caller = session();
    let mut admitted = Vec::new();
    for _ in 0..16 {
        let mut active = coordinator.wait_first_fire(&caller, wait_for(12));
        assert!(poll_once(&mut active).is_pending());
        admitted.push(active);
    }
    assert_eq!(link.observed_waits.lock().unwrap().len(), 16);
    assert_eq!(
        coordinator.wait_first_fire(&caller, wait_for(12)).await,
        Err(WakeToolRefusal::WaitCapacityReached)
    );
    drop(admitted.pop());
    let mut replacement = coordinator.wait_first_fire(&caller, wait_for(12));
    assert!(poll_once(&mut replacement).is_pending());
    assert_eq!(link.observed_waits.lock().unwrap().len(), 17);
}
