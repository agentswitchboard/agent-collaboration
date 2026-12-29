//! `approvals/R51`, `R52` at physical admission: `ApprovalNotice`s never hold more than 8 open
//! slots, so the other 56 stay free for endings, schedule starts and creates; a notice past the
//! cap is refused `CentralFault` without closing the link; a wrong machine is `WrongTarget` even
//! at the cap; settling a notice frees its slot; and a lane that closes answers its queued
//! calls `UnknownCall` instead of dropping them. The generated history checks every arrival of
//! every kind (announced or not) against an independently written model of the admission order:
//! duplicate, the 4,096 seen bound, unannounced kind, physical target, notice cap, shared limit.
//!
//! Every bound here is the oracle's own literal (8, 56, 64, 4,096), never the production
//! constant, so a wrong constant in the table fails these tests.

use std::{
    collections::{BTreeSet, VecDeque},
    sync::Arc,
};

use central_link_client::{MacCallOutcome, RegisteredConnection};
use central_link_protocol::{
    HandledMacCalls, LinkCallRefusal, MacCall, MacCallKind, MacCallReply,
    approval_rpc::ApprovalNoticeReply,
};
use hegel::generators as gs;
use serde_json::json;
use workspace_ids::{MachineId, RouterRunId};

use super::tests::{correlation, ending_call, ending_target, registered_connection};
use super::{MacCallArrival, MacCallIntake, MacCallTable};

/// The oracle's bounds, restated from the DEL-15 program design.
const NOTICE_CAP: usize = 8;
const SHARED_CAP: usize = 64;
const SLOTS_LEFT_BY_NOTICES: usize = 56;
const SEEN_BOUND: usize = 4_096;

const ORGANIZATION: &str = "01934a50-1000-7000-8000-000000000001";
const ENROLLMENT: &str = "01934a50-1000-7000-8000-000000000003";
const OTHER_MACHINE: &str = "01934a50-1000-7000-8000-0000000000ff";

fn notice_call(machine: &str, enrollment: &str) -> Box<MacCall> {
    Box::new(
        serde_json::from_value(json!({
            "call": "approvalNotice",
            "envelope": {
                "target": {
                    "organizationId": ORGANIZATION,
                    "machineId": machine,
                    "enrollmentId": enrollment,
                    "sessionId": "01934a50-1000-7000-8000-000000000020"
                },
                "body": {"requestId": "01934a50-1000-7000-8000-000000000030"}
            }
        }))
        .unwrap(),
    )
}

fn schedule_call(machine: &str) -> Box<MacCall> {
    Box::new(
        serde_json::from_value(json!({
            "call": "startScheduleRun",
            "envelope": {
                "target": {"organizationId": ORGANIZATION, "machineId": machine},
                "body": {
                    "runId": "01934a50-1000-7000-8000-000000000040",
                    "scheduleId": "01934a50-1000-7000-8000-000000000041",
                    "attempt": 0, "dueAt": "2030-01-01T10:00:00Z",
                    "machineId": machine, "sessionId": "provider/session-1",
                    "frozenInstruction": "summarise", "openIfUnloaded": true,
                    "runTimeoutSeconds": 3600
                }
            }
        }))
        .unwrap(),
    )
}

fn create_call(machine: &str) -> Box<MacCall> {
    Box::new(
        serde_json::from_value(json!({
            "call": "createSession",
            "envelope": {
                "target": {
                    "organizationId": ORGANIZATION,
                    "machineId": machine,
                    "enrollmentId": ENROLLMENT
                },
                "body": {
                    "operationId": "01934a50-1000-7000-8000-000000000050",
                    "grant": "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
                    "workspaceId": "01934a50-1000-7000-8000-000000000051",
                    "agentProgram": "claude",
                    "workingDirectory": "/srv/repo",
                    "access": "workspaceWrite",
                    "mode": "default",
                    "creator": {
                        "kind": "person",
                        "personId": "01934a50-1000-7000-8000-000000000052"
                    }
                }
            }
        }))
        .unwrap(),
    )
}

fn announced(kinds: Vec<MacCallKind>) -> HandledMacCalls {
    HandledMacCalls::try_from(kinds).unwrap()
}

fn every_kind() -> HandledMacCalls {
    announced(vec![
        MacCallKind::DeliverEnding,
        MacCallKind::ApprovalNotice,
        MacCallKind::StartScheduleRun,
        MacCallKind::CreateSession,
        MacCallKind::SessionAdmissionApproved,
    ])
}

struct Lane {
    registered: RegisteredConnection,
    machine: MachineId,
    run: RouterRunId,
    intake: Arc<MacCallIntake>,
    table: MacCallTable,
    handled: HandledMacCalls,
}

impl Lane {
    fn new(run_suffix: u32, handled: HandledMacCalls) -> Self {
        let (registered, machine, run) = registered_connection(run_suffix);
        let intake = Arc::new(MacCallIntake::default());
        intake.open(registered.admitted().connection.clone());
        Self {
            registered,
            machine,
            run,
            intake,
            table: MacCallTable::default(),
            handled,
        }
    }

    fn arrive(&mut self, index: usize, call: Box<MacCall>) -> MacCallArrival {
        self.table.admit_call(
            correlation(index),
            self.registered.clone(),
            call,
            &self.handled,
            &self.machine,
            &self.intake,
        )
    }

    fn notice(&self) -> Box<MacCall> {
        notice_call(self.machine.as_str(), ENROLLMENT)
    }

    fn ending(&self) -> Box<MacCall> {
        ending_call(ending_target(&self.machine, &self.run))
    }

    fn schedule(&self) -> Box<MacCall> {
        schedule_call(self.machine.as_str())
    }

    fn create(&self) -> Box<MacCall> {
        create_call(self.machine.as_str())
    }

    /// Answers the oldest queued call and starts writing it, as the link driver does.
    fn settle_one(&mut self) -> bool {
        let Some(call) = self.intake.try_next_call() else {
            return false;
        };
        let _ = call.answer.refuse(LinkCallRefusal::UnknownCall);
        let _ = self.table.try_poll_dropped();
        let Some((id, _)) = self.table.begin_write() else {
            return false;
        };
        self.table.write_flushed(&id);
        true
    }
}

#[test]
fn eight_stalled_notices_leave_fifty_six_slots_for_endings_schedules_and_creates() {
    // Arrange
    let mut lane = Lane::new(40, every_kind());

    // Act / Assert: eight notices are handed over.
    for index in 0..NOTICE_CAP {
        assert_eq!(
            lane.arrive(index, lane.notice()),
            MacCallArrival::HandedOver
        );
    }
    // The ninth notice is refused at admission; the link stays open.
    assert_eq!(
        lane.arrive(100, lane.notice()),
        MacCallArrival::Refuse(LinkCallRefusal::CentralFault)
    );
    // A wrong machine wins over the cap.
    assert_eq!(
        lane.arrive(101, notice_call(OTHER_MACHINE, ENROLLMENT)),
        MacCallArrival::Refuse(LinkCallRefusal::WrongTarget)
    );
    // A valid machine with another enrollment is still the cap's: the driver never sees it.
    assert_eq!(
        lane.arrive(
            102,
            notice_call(
                lane.machine.as_str(),
                "01934a50-1000-7000-8000-0000000000ee"
            )
        ),
        MacCallArrival::Refuse(LinkCallRefusal::CentralFault)
    );
    // All 56 other slots stay free, for every other kind in turn.
    for index in 0..SLOTS_LEFT_BY_NOTICES {
        let call = match index % 3 {
            0 => lane.ending(),
            1 => lane.schedule(),
            _ => lane.create(),
        };
        assert_eq!(
            lane.arrive(200 + index, call),
            MacCallArrival::HandedOver,
            "slot {index}"
        );
    }
    assert_eq!(lane.table.open_call_count(), SHARED_CAP);
    assert_eq!(lane.table.open_notice_count(), NOTICE_CAP);
    // Filling the history cannot free a live slot or reorder refusal checks.
    for index in 1_000..6_001 {
        assert_eq!(
            lane.arrive(index, lane.notice()),
            MacCallArrival::Refuse(LinkCallRefusal::CentralFault)
        );
    }
    assert_eq!(lane.arrive(6_000, lane.notice()), MacCallArrival::Duplicate);
    assert_eq!(lane.arrive(0, lane.notice()), MacCallArrival::Duplicate);
    assert_eq!(lane.arrive(200, lane.ending()), MacCallArrival::Duplicate);
    assert_eq!(
        lane.arrive(6_001, notice_call(OTHER_MACHINE, ENROLLMENT)),
        MacCallArrival::Refuse(LinkCallRefusal::WrongTarget)
    );
    // Only now does the shared limit close the link.
    assert_eq!(
        lane.arrive(400, lane.schedule()),
        MacCallArrival::CloseConnection
    );
}

#[test]
fn fifty_six_stalled_other_calls_still_leave_room_for_eight_notices() {
    // Arrange: the inverse stall, every non-notice slot held first.
    let mut lane = Lane::new(44, every_kind());
    for index in 0..SLOTS_LEFT_BY_NOTICES {
        let call = match index % 3 {
            0 => lane.ending(),
            1 => lane.schedule(),
            _ => lane.create(),
        };
        assert_eq!(lane.arrive(index, call), MacCallArrival::HandedOver);
    }

    // Act / Assert
    for index in 0..NOTICE_CAP {
        assert_eq!(
            lane.arrive(100 + index, lane.notice()),
            MacCallArrival::HandedOver
        );
    }
    assert_eq!(
        lane.arrive(200, lane.notice()),
        MacCallArrival::Refuse(LinkCallRefusal::CentralFault),
        "the notice cap answers before the shared limit"
    );
    assert_eq!(
        lane.arrive(201, lane.ending()),
        MacCallArrival::CloseConnection
    );
}

#[test]
fn a_settled_notice_frees_its_slot_for_the_next_notice() {
    // Arrange
    let mut lane = Lane::new(41, every_kind());
    for index in 0..NOTICE_CAP {
        assert_eq!(
            lane.arrive(index, lane.notice()),
            MacCallArrival::HandedOver
        );
    }

    // Act: the first notice is answered and its reply starts writing.
    let first = lane.intake.try_next_call().unwrap();
    let MacCall::ApprovalNotice(envelope) = *first.request else {
        panic!("expected a notice");
    };
    first
        .answer
        .answer(MacCallReply::approval_notice(
            envelope.target,
            ApprovalNoticeReply::Received {},
        ))
        .unwrap();
    assert!(!lane.table.try_poll_dropped());
    assert!(lane.table.begin_write().is_some());

    // Assert
    assert_eq!(lane.table.open_notice_count(), 7);
    assert_eq!(lane.arrive(50, lane.notice()), MacCallArrival::HandedOver);
    assert_eq!(
        lane.arrive(51, lane.notice()),
        MacCallArrival::Refuse(LinkCallRefusal::CentralFault)
    );
}

#[test]
fn a_closing_lane_refuses_its_queued_calls_instead_of_dropping_them() {
    // Arrange: two calls handed over and still queued.
    let mut lane = Lane::new(42, every_kind());
    assert_eq!(lane.arrive(1, lane.notice()), MacCallArrival::HandedOver);
    assert_eq!(lane.arrive(2, lane.ending()), MacCallArrival::HandedOver);

    // Act
    lane.intake.close_permanently();

    // Assert: both answers arrive as refusals; none is dropped, so the link stays open.
    assert!(
        !lane.table.try_poll_dropped(),
        "a dropped answer closes the link"
    );
    let mut written = 0;
    while let Some((_, response)) = lane.table.begin_write() {
        assert_eq!(
            response,
            central_link_client::MacCallResponse::Refused(LinkCallRefusal::UnknownCall)
        );
        written += 1;
    }
    assert_eq!(written, 2);
    assert_eq!(lane.table.open_call_count(), 0);
    assert_eq!(lane.table.open_notice_count(), 0);
    let _ = MacCallOutcome::Dropped;
}

/// One arrival of a generated history on one live connection.
#[derive(Clone, Copy, Debug)]
enum Arrival {
    Notice,
    WrongMachineNotice,
    Ending,
    WrongRunEnding,
    Schedule,
    /// `createSession`, which this lane does not announce.
    UnannouncedCreate,
}

impl Arrival {
    const fn is_notice(self) -> bool {
        matches!(self, Self::Notice | Self::WrongMachineNotice)
    }

    const fn is_announced(self) -> bool {
        !matches!(self, Self::UnannouncedCreate)
    }

    const fn is_wrong_target(self) -> bool {
        matches!(self, Self::WrongMachineNotice | Self::WrongRunEnding)
    }
}

/// The admission order restated from the DEL-15 program design, without the table's code.
#[derive(Default)]
struct Model {
    seen: BTreeSet<usize>,
    open_notices: usize,
    open_others: usize,
    queued_notices: VecDeque<(usize, bool)>,
    completed: VecDeque<usize>,
}

impl Model {
    fn expect(&mut self, index: usize, arrival: Arrival) -> MacCallArrival {
        if self.seen.contains(&index) {
            return MacCallArrival::Duplicate;
        }
        if self.seen.len() == SEEN_BOUND {
            assert!(self.seen.remove(&self.completed.pop_front().unwrap()));
        }
        let refusal = if !arrival.is_announced() {
            Some(LinkCallRefusal::UnknownCall)
        } else if arrival.is_wrong_target() {
            Some(LinkCallRefusal::WrongTarget)
        } else if arrival.is_notice() && self.open_notices >= NOTICE_CAP {
            Some(LinkCallRefusal::CentralFault)
        } else {
            None
        };
        if let Some(refusal) = refusal {
            self.seen.insert(index);
            self.completed.push_back(index);
            return MacCallArrival::Refuse(refusal);
        }
        if self.open_notices + self.open_others >= SHARED_CAP {
            return MacCallArrival::CloseConnection;
        }
        self.seen.insert(index);
        if arrival.is_notice() {
            self.open_notices += 1;
        } else {
            self.open_others += 1;
        }
        self.queued_notices.push_back((index, arrival.is_notice()));
        MacCallArrival::HandedOver
    }

    fn settle(&mut self) -> bool {
        let Some((id, notice)) = self.queued_notices.pop_front() else {
            return false;
        };
        self.completed.push_back(id);
        if notice {
            self.open_notices -= 1;
        } else {
            self.open_others -= 1;
        }
        true
    }
}

fn call_for(lane: &Lane, arrival: Arrival) -> Box<MacCall> {
    match arrival {
        Arrival::Notice => lane.notice(),
        Arrival::WrongMachineNotice => notice_call(OTHER_MACHINE, ENROLLMENT),
        Arrival::Ending => lane.ending(),
        Arrival::WrongRunEnding => ending_call(ending_target(
            &lane.machine,
            &"01934a50-1000-7000-8000-0000000000dd".parse().unwrap(),
        )),
        Arrival::Schedule => lane.schedule(),
        Arrival::UnannouncedCreate => lane.create(),
    }
}

fn draw_arrival(case: &hegel::TestCase) -> Arrival {
    match case.draw(gs::integers::<u8>().min_value(0).max_value(9)) {
        0..=2 => Arrival::Notice,
        3 => Arrival::WrongMachineNotice,
        4..=5 => Arrival::Ending,
        6 => Arrival::WrongRunEnding,
        7 => Arrival::Schedule,
        _ => Arrival::UnannouncedCreate,
    }
}

#[path = "mac_call_notice_cap_reached.rs"]
mod reached;
use reached::Reached;

#[test]
fn every_arrival_matches_the_admission_model_and_reaches_every_outcome() {
    // Act
    let mut reached = Reached::default();
    hegel::Hegel::new(|case: hegel::TestCase| admission_history(&case, &mut reached))
        .settings(hegel::Settings::new().test_cases(200))
        .run();

    // Assert: the campaign reached every outcome of the admission order, for all four kinds.
    assert!(reached.duplicate > 0, "{reached:?}");
    assert!(reached.history_recycled > 0, "{reached:?}");
    assert!(reached.unannounced_refused > 0, "{reached:?}");
    assert!(reached.wrong_target_refused > 0, "{reached:?}");
    assert!(reached.notice_cap_refused > 0, "{reached:?}");
    assert!(reached.shared_cap_closed > 0, "{reached:?}");
    assert!(
        reached.handed_over.iter().all(|count| *count > 0),
        "{reached:?}"
    );
}

fn admission_history(case: &hegel::TestCase, reached: &mut Reached) {
    // Arrange: the lane announces endings, notices and schedule starts, not creates.
    let mut lane = Lane::new(
        43,
        announced(vec![
            MacCallKind::DeliverEnding,
            MacCallKind::ApprovalNotice,
            MacCallKind::StartScheduleRun,
        ]),
    );
    let mut model = Model::default();
    let steps = case.draw(gs::integers::<usize>().min_value(1).max_value(120));
    let mut next_index = 0;

    for _ in 0..steps {
        // Act / Assert
        match case.draw(gs::integers::<u8>().min_value(0).max_value(10)) {
            0..=4 => {
                let arrival = draw_arrival(case);
                let index = next_index;
                next_index += 1;
                let expected = model.expect(index, arrival);
                let actual = lane.arrive(index, call_for(&lane, arrival));
                assert_eq!(actual, expected, "{arrival:?} at {index}");
                reached.record(arrival, actual, model.seen.len());
                if actual == MacCallArrival::CloseConnection {
                    return;
                }
            }
            5 => {
                // A repeat of any earlier correlation, of any kind.
                if next_index > 0 {
                    let index = case.draw(
                        gs::integers::<usize>()
                            .min_value(0)
                            .max_value(next_index - 1),
                    );
                    let arrival = draw_arrival(case);
                    let expected = model.expect(index, arrival);
                    let actual = lane.arrive(index, call_for(&lane, arrival));
                    assert_eq!(actual, expected);
                    reached.record(arrival, actual, model.seen.len());
                    if actual == MacCallArrival::CloseConnection {
                        return;
                    }
                }
            }
            6 => {
                // A burst of unannounced calls spends seen correlations toward the bound. Each is
                // refused and seen without holding a slot, so half the bursts, longer than the
                // bound itself, always reach it whatever came before.
                let burst = if case.draw(gs::integers::<u8>().min_value(0).max_value(1)) == 0 {
                    case.draw(gs::integers::<usize>().min_value(1).max_value(900))
                } else {
                    case.draw(
                        gs::integers::<usize>()
                            .min_value(SEEN_BOUND + 1)
                            .max_value(SEEN_BOUND + 100),
                    )
                };
                for _ in 0..burst {
                    let index = next_index;
                    next_index += 1;
                    let expected = model.expect(index, Arrival::UnannouncedCreate);
                    let actual = lane.arrive(index, lane.create());
                    assert_eq!(actual, expected, "burst call {index}");
                    reached.record(Arrival::UnannouncedCreate, actual, model.seen.len());
                    assert_ne!(actual, MacCallArrival::CloseConnection);
                }
            }
            7 => {
                // A burst of announced arrivals with nothing settled, toward the shared limit.
                let burst = case.draw(gs::integers::<usize>().min_value(1).max_value(70));
                for _ in 0..burst {
                    let arrival = draw_arrival(case);
                    let index = next_index;
                    next_index += 1;
                    let expected = model.expect(index, arrival);
                    let actual = lane.arrive(index, call_for(&lane, arrival));
                    assert_eq!(actual, expected, "{arrival:?} at {index}");
                    reached.record(arrival, actual, model.seen.len());
                    if actual == MacCallArrival::CloseConnection {
                        return;
                    }
                }
            }
            _ => assert_eq!(lane.settle_one(), model.settle()),
        }
        assert_eq!(lane.table.open_notice_count(), model.open_notices);
        assert!(lane.table.open_notice_count() <= NOTICE_CAP);
        assert_eq!(
            lane.table.open_call_count(),
            model.open_notices + model.open_others
        );
    }
}

#[test]
fn the_four_thousand_ninety_seventh_correlation_recycles_a_refusal_for_a_notice() {
    // Arrange: 4,096 distinct correlations seen, all refused.
    let mut lane = Lane::new(
        45,
        announced(vec![
            MacCallKind::DeliverEnding,
            MacCallKind::ApprovalNotice,
        ]),
    );
    for index in 0..SEEN_BOUND {
        assert_eq!(
            lane.arrive(index, lane.create()),
            MacCallArrival::Refuse(LinkCallRefusal::UnknownCall)
        );
    }

    // Act / Assert: a repeat is still a duplicate; a fresh notice takes the oldest refusal’s slot.
    assert_eq!(lane.arrive(0, lane.notice()), MacCallArrival::Duplicate);
    assert_eq!(
        lane.arrive(SEEN_BOUND, lane.notice()),
        MacCallArrival::HandedOver
    );
}
