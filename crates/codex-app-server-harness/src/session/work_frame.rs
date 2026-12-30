//! Owned frame retained by the run ledger until the hand-over commits.
use serde_json::Value;
use switchboard_harness_contracts::{
    DispatchAuthorization, ReservedWorkReply, SteerIdlePolicy, TurnId,
};

pub(crate) enum Work {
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

pub(crate) struct PendingPrompt {
    pub(crate) turn: TurnId,
    pub(super) client_id: String,
    pub(super) auth: DispatchAuthorization,
    pub(super) reply: ReservedWorkReply,
    pub(super) response: String,
}
