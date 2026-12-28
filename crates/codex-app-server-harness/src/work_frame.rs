//! Owned frame retained by the run ledger until the hand-over commits.
use serde_json::Value;
use switchboard_harness_contracts::{
    DispatchAuthorization, ReservedWorkReply, SteerIdlePolicy, TurnId,
};

pub(crate) enum Work {
    Unsubscribe,
    Input {
        auth: DispatchAuthorization,
        turn: TurnId,
        kind: InputKind,
        input: Vec<Value>,
        reply: ReservedWorkReply,
    },
    Interrupt(TurnId),
}
#[derive(Clone, Copy)]
pub(crate) enum InputKind {
    Prompt,
    Steer(SteerIdlePolicy),
}
