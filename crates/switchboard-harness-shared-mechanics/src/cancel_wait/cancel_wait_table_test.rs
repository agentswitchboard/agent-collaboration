use super::*;
use switchboard_harness_contracts::{
    AuthorizationTarget, InputId, OwnerIncarnation, ReservedReply, SessionGeneration, TurnId,
};

pub(super) fn key(sequence: u64) -> DispatchAuthorization {
    DispatchAuthorization {
        incarnation: OwnerIncarnation("019ac19f-aa00-7000-8000-000000000001".parse().unwrap()),
        run: SessionGeneration::from_number(1),
        input_id: InputId::new("cancel").unwrap(),
        authorization_seq: sequence,
        target: AuthorizationTarget::ExistingTurn {
            turn: TurnId("019ac19f-aa00-7000-8000-000000000002".parse().unwrap()),
        },
    }
}

struct Reply(std::sync::mpsc::Sender<WorkReply>);
impl ReservedReply<WorkReply> for Reply {
    fn send(self: Box<Self>, reply: WorkReply) {
        self.0.send(reply).unwrap();
    }
}
pub(super) fn reservation() -> (
    ReplyAdmission<WorkReply>,
    std::sync::mpsc::Receiver<WorkReply>,
) {
    let (tx, rx) = std::sync::mpsc::channel();
    (ReplyAdmission::Reserved(Box::new(Reply(tx))), rx)
}

#[test]
fn refused_reservations_preserve_both_absence_and_an_incumbent() {
    for (state, reason) in [
        (WriterState::Full, CancelReservationRefusal::Full),
        (WriterState::Stopped, CancelReservationRefusal::Stopped),
    ] {
        let mut table = CancelWaitTable::new();
        for existing in [false, true] {
            if existing {
                assert!(matches!(
                    table.begin(key(1), 1, &mut || reservation().0),
                    CancelWaitBegin::Waiting { .. }
                ));
            }
            let mut calls = 0;
            let result = table.begin(key(1), 2, &mut || {
                calls += 1;
                ReplyAdmission::Refused(state)
            });
            assert!(matches!(result,CancelWaitBegin::Refused(r) if r==reason));
            assert_eq!(calls, 1);
            assert_eq!(
                table.pending.get(&key(1)).map(Arc::as_ref),
                existing.then_some(&1)
            );
        }
    }
}

#[test]
fn take_consumes_the_latest_drain_and_only_expiration_reads_its_snapshot() {
    let mut table = CancelWaitTable::new();
    for wait in [CancelDrainWait::Expired, CancelDrainWait::Drained] {
        for value in [1, 2] {
            let (reserved, rx) = reservation();
            let mut reply = Some(reserved);
            let CancelWaitBegin::Waiting { completion, drain } =
                table.begin(key(1), value, &mut || reply.take().unwrap())
            else {
                panic!("reserved")
            };
            assert!(Arc::ptr_eq(&drain, &table.pending[&key(1)]));
            completion.send(WorkReply::ConnectionLost);
            assert_eq!(rx.try_recv(), Ok(WorkReply::ConnectionLost));
        }
        let pending = vec![PendingTurnResponse {
            method: "permission",
            request_id: "2".into(),
        }];
        let report = table.take_report(&key(1), wait, |value| {
            assert_eq!(wait, CancelDrainWait::Expired);
            assert_eq!(*value, 2);
            pending.clone()
        });
        assert_eq!(
            report,
            match wait {
                CancelDrainWait::Expired => CancelDrainReport::Expired { pending },
                CancelDrainWait::Drained => CancelDrainReport::Drained,
            }
        );
        assert_eq!(table.state_of(&key(1)), CancelWaitState::Absent);
        assert_eq!(
            table.take_report(&key(1), CancelDrainWait::Expired, |_| panic!(
                "already consumed"
            )),
            CancelDrainReport::Expired { pending: vec![] }
        );
    }
}

#[test]
fn discard_consumes_only_the_exact_authorization_once() {
    let mut table = CancelWaitTable::new();
    for n in [1, 2] {
        assert!(matches!(
            table.begin(key(n), (), &mut || reservation().0),
            CancelWaitBegin::Waiting { .. }
        ));
    }
    assert!(table.discard(&key(1)));
    assert!(!table.discard(&key(1)));
    assert!(table.discard(&key(2)));
}
