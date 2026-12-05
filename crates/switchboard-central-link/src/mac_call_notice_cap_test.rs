//! `approvals/R51`, `R52` at physical admission: `ApprovalNotice`s never hold more than 8 open
//! slots, so the other 56 stay free; a notice past the cap is refused `CentralFault` without
//! closing the link; a wrong machine is `WrongTarget` even at the cap; settling a notice frees
//! its slot; and a lane that closes answers its queued calls `UnknownCall` instead of dropping
//! them. The generated history checks every arrival against an independently written model of
//! the admission order (duplicate, seen bound, physical target, notice cap, shared limit).

use std::{collections::BTreeSet, sync::Arc};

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
use crate::mac_call_policy::{MAX_OPEN_APPROVAL_NOTICES, MAX_OPEN_MAC_CALLS};

const OTHER_MACHINE: &str = "01934a50-1000-7000-8000-0000000000ff";

fn notice_call(machine: &str, enrollment: &str) -> Box<MacCall> {
    Box::new(
        serde_json::from_value(json!({
            "call": "approvalNotice",
            "envelope": {
                "target": {
                    "organizationId": "01934a50-1000-7000-8000-000000000001",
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

fn handled() -> HandledMacCalls {
    HandledMacCalls::try_from(vec![MacCallKind::DeliverEnding, MacCallKind::ApprovalNotice])
        .unwrap()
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
    fn new(run_suffix: u32) -> Self {
        let (registered, machine, run) = registered_connection(run_suffix);
        let intake = Arc::new(MacCallIntake::default());
        intake.open(registered.admitted().connection.clone());
        Self {
            registered,
            machine,
            run,
            intake,
            table: MacCallTable::default(),
            handled: handled(),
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
        notice_call(self.machine.as_str(), "01934a50-1000-7000-8000-000000000003")
    }

    fn ending(&self) -> Box<MacCall> {
        ending_call(ending_target(&self.machine, &self.run))
    }

    /// Answers the oldest queued call and starts writing it, as the link driver does.
    fn settle_one(&mut self) -> bool {
        let Some(call) = self.intake.try_next_call() else {
            return false;
        };
        let _ = call.answer.refuse(LinkCallRefusal::UnknownCall);
        let _ = self.table.try_poll_dropped();
        self.table.begin_write().is_some()
    }
}

#[test]
fn eight_stalled_notices_leave_fifty_six_slots_for_every_other_call() {
    // Arrange
    let mut lane = Lane::new(40);

    // Act / Assert: eight notices are handed over.
    for index in 0..MAX_OPEN_APPROVAL_NOTICES {
        assert_eq!(lane.arrive(index, lane.notice()), MacCallArrival::HandedOver);
    }
    // The ninth notice is refused at admission; the link stays open.
    assert_eq!(
        lane.arrive(100, lane.notice()),
        MacCallArrival::Refuse(LinkCallRefusal::CentralFault)
    );
    // A wrong machine wins over the cap.
    assert_eq!(
        lane.arrive(
            101,
            notice_call(OTHER_MACHINE, "01934a50-1000-7000-8000-000000000003")
        ),
        MacCallArrival::Refuse(LinkCallRefusal::WrongTarget)
    );
    // A valid machine with another enrollment is still the cap's: the driver never sees it.
    assert_eq!(
        lane.arrive(
            102,
            notice_call(lane.machine.as_str(), "01934a50-1000-7000-8000-0000000000ee")
        ),
        MacCallArrival::Refuse(LinkCallRefusal::CentralFault)
    );
    // All 56 other slots stay free.
    let others = MAX_OPEN_MAC_CALLS - MAX_OPEN_APPROVAL_NOTICES;
    for index in 0..others {
        assert_eq!(
            lane.arrive(200 + index, lane.ending()),
            MacCallArrival::HandedOver,
            "slot {index}"
        );
    }
    assert_eq!(lane.table.open_call_count(), MAX_OPEN_MAC_CALLS);
    assert_eq!(lane.table.open_notice_count(), MAX_OPEN_APPROVAL_NOTICES);
    // Only now does the shared limit close the link.
    assert_eq!(lane.arrive(400, lane.ending()), MacCallArrival::CloseConnection);
}

#[test]
fn a_settled_notice_frees_its_slot_for_the_next_notice() {
    // Arrange
    let mut lane = Lane::new(41);
    for index in 0..MAX_OPEN_APPROVAL_NOTICES {
        assert_eq!(lane.arrive(index, lane.notice()), MacCallArrival::HandedOver);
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
    assert_eq!(lane.table.open_notice_count(), MAX_OPEN_APPROVAL_NOTICES - 1);
    assert_eq!(lane.arrive(50, lane.notice()), MacCallArrival::HandedOver);
    assert_eq!(
        lane.arrive(51, lane.notice()),
        MacCallArrival::Refuse(LinkCallRefusal::CentralFault)
    );
}

#[test]
fn a_closing_lane_refuses_its_queued_calls_instead_of_dropping_them() {
    // Arrange: two calls handed over and still queued.
    let mut lane = Lane::new(42);
    assert_eq!(lane.arrive(1, lane.notice()), MacCallArrival::HandedOver);
    assert_eq!(lane.arrive(2, lane.ending()), MacCallArrival::HandedOver);

    // Act
    lane.intake.close_permanently();

    // Assert: both answers arrive as refusals; none is dropped, so the link stays open.
    assert!(!lane.table.try_poll_dropped(), "a dropped answer closes the link");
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

/// One step of a generated history on one live connection.
#[derive(Clone, Copy, Debug)]
enum Step {
    Notice,
    WrongMachineNotice,
    Ending,
    RepeatLast,
    Settle,
}

/// The admission order restated from the DEL-15 program design, without the table's code.
#[derive(Default)]
struct Model {
    seen: BTreeSet<usize>,
    open_notices: usize,
    open_others: usize,
    queued_kinds: std::collections::VecDeque<bool>,
}

impl Model {
    fn expect(&mut self, index: usize, notice: bool, wrong_machine: bool) -> MacCallArrival {
        if !self.seen.insert(index) {
            return MacCallArrival::Duplicate;
        }
        if wrong_machine {
            return MacCallArrival::Refuse(LinkCallRefusal::WrongTarget);
        }
        if notice && self.open_notices >= MAX_OPEN_APPROVAL_NOTICES {
            return MacCallArrival::Refuse(LinkCallRefusal::CentralFault);
        }
        if self.open_notices + self.open_others >= MAX_OPEN_MAC_CALLS {
            return MacCallArrival::CloseConnection;
        }
        if notice {
            self.open_notices += 1;
        } else {
            self.open_others += 1;
        }
        self.queued_kinds.push_back(notice);
        MacCallArrival::HandedOver
    }

    fn settle(&mut self) -> bool {
        match self.queued_kinds.pop_front() {
            Some(true) => self.open_notices -= 1,
            Some(false) => self.open_others -= 1,
            None => return false,
        }
        true
    }
}

#[hegel::test(test_cases = 300)]
fn every_arrival_matches_the_admission_model(case: hegel::TestCase) {
    // Arrange
    let mut lane = Lane::new(43);
    let mut model = Model::default();
    let steps = case.draw(gs::integers::<usize>().min_value(1).max_value(160));
    let mut next_index = 0;
    let mut last = None;

    for _ in 0..steps {
        let step = match case.draw(gs::integers::<u8>().min_value(0).max_value(9)) {
            0..=3 => Step::Notice,
            4 => Step::WrongMachineNotice,
            5..=6 => Step::Ending,
            7 => Step::RepeatLast,
            _ => Step::Settle,
        };
        // Act / Assert
        match step {
            Step::Settle => assert_eq!(lane.settle_one(), model.settle()),
            Step::RepeatLast => {
                if let Some(index) = last {
                    let expected = model.expect(index, true, false);
                    assert_eq!(lane.arrive(index, lane.notice()), expected, "{step:?}");
                }
            }
            Step::Notice | Step::WrongMachineNotice | Step::Ending => {
                let index = next_index;
                next_index += 1;
                last = Some(index);
                let (call, notice, wrong) = match step {
                    Step::Notice => (lane.notice(), true, false),
                    Step::WrongMachineNotice => (
                        notice_call(OTHER_MACHINE, "01934a50-1000-7000-8000-000000000003"),
                        true,
                        true,
                    ),
                    Step::Ending | Step::RepeatLast | Step::Settle => (lane.ending(), false, false),
                };
                let expected = model.expect(index, notice, wrong);
                let actual = lane.arrive(index, call);
                assert_eq!(actual, expected, "{step:?} at {index}");
                if actual == MacCallArrival::CloseConnection {
                    return;
                }
            }
        }
        assert_eq!(lane.table.open_notice_count(), model.open_notices);
        assert!(lane.table.open_notice_count() <= MAX_OPEN_APPROVAL_NOTICES);
        assert_eq!(
            lane.table.open_call_count(),
            model.open_notices + model.open_others
        );
    }
}
