#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]

use switchboard_coordination_ports::keep_warm_tools::KeepWarmToolRefusal;

use super::keep_warm_reply;
use crate::{CallNotReached, CentralWorkOutcome};

#[test]
fn keep_warm_lane_full_maps_to_central_busy() {
    for is_write in [false, true] {
        assert_eq!(
            keep_warm_reply(
                CentralWorkOutcome::NotReached(CallNotReached::LaneFull),
                is_write,
            ),
            Err(KeepWarmToolRefusal::CentralBusy {})
        );
    }
}
#[test]
fn keep_warm_preserves_queue_and_gate_refusals() {
    let refused = |status| {
        CentralWorkOutcome::RefusedByLink(crate::CentralWorkRefusal {
            status,
            reason: crate::MessageSystemReason::NoReason,
        })
    };
    for (outcome, expected) in [
        (
            CentralWorkOutcome::NotReached(CallNotReached::WaitLineDeadline),
            KeepWarmToolRefusal::WaitLineDeadline {},
        ),
        (
            refused(crate::CentralWorkRefusalStatus::LinkChanged),
            KeepWarmToolRefusal::LinkChanged {},
        ),
        (
            refused(crate::CentralWorkRefusalStatus::RunRetired),
            KeepWarmToolRefusal::RunRetired {},
        ),
    ] {
        assert_eq!(keep_warm_reply(outcome, false), Err(expected));
    }
}
