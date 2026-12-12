use super::{
    DurableOutcome, OperationScope, apply_durable_row_reconciliation, operation_admission_conflict,
};
use crate::uncertainty_cell_machine::{UncertaintyCellMachine, UncertaintyEvent, UnknownOutcomes};
use central_engine_test_support::reach::ReachTracker;
use hegel::generators as gs;
use state_machine_core::StateMachine;
use uuid::Uuid;

#[test]
fn concurrent_creates_and_reconciliation_preserve_other_holds() {
    let mut reach = ReachTracker::new(&[
        "same account",
        "other account",
        "wide",
        "session",
        "released",
    ]);
    let scopes = [
        OperationScope::AccountCreate(Uuid::from_u128(0x00000000000070008000000000000001)),
        OperationScope::AccountCreate(Uuid::from_u128(0x00000000000070008000000000000002)),
        OperationScope::Session(1u8),
        OperationScope::BindingWide,
    ];
    hegel::Hegel::new(|case| {
        type Machine = UncertaintyCellMachine<u8, OperationScope<u8>>;
        let mut holds = UnknownOutcomes::default();
        let mut active = [false; 4];
        for _ in 0..32 {
            let i = case.draw(gs::integers::<u8>().max_value(3));
            let j = case.draw(gs::integers::<u8>().max_value(3));
            let existing = scopes[usize::from(i)];
            let incoming = scopes[usize::from(j)];
            assert_eq!(
                operation_admission_conflict(existing, incoming),
                i == 3 || i == j
            );
            reach.mark(match (i, j) {
                (3, _) => "wide",
                (2, _) | (_, 2 | 3) => "session",
                _ if i == j => "same account",
                _ => "other account",
            });
            let settle = case.draw(gs::booleans());
            let status = if settle {
                DurableOutcome::TerminalNotReconcilable
            } else {
                DurableOutcome::Unknown
            };
            let is_prompt = matches!(existing, OperationScope::Session(_));
            let hold = apply_durable_row_reconciliation(&existing, is_prompt, status);
            assert_eq!(hold, !settle || i == 3);
            if hold {
                holds = Machine::transition(
                    &holds,
                    UncertaintyEvent::BecameUnknown {
                        operation: i,
                        target: existing.uncertainty_key(),
                    },
                )
                .unwrap()
                .0;
            } else if active[usize::from(i)] {
                holds = Machine::transition(&holds, UncertaintyEvent::Reconciled { operation: i })
                    .unwrap()
                    .0;
                if i < 2 {
                    reach.mark("released");
                }
            }
            active[usize::from(i)] = hold;
            let check = Machine::transition(
                &holds,
                UncertaintyEvent::AdmissionCheck {
                    target: incoming.uncertainty_key(),
                },
            );
            assert_eq!(check.is_err(), active[3] || active[usize::from(j)]);
        }
    })
    .run();
    eprintln!("{reach:?}");
    reach.assert_all_reached();
}

#[test]
fn unresolved_non_prompt_session_operation_still_blocks() {
    assert!(apply_durable_row_reconciliation(
        &OperationScope::Session(1u8),
        false,
        DurableOutcome::TerminalNotReconcilable
    ));
}
