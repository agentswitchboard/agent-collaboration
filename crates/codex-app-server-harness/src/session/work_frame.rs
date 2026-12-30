//! Owned frame retained by the run ledger until the hand-over commits.
use serde_json::Value;
use switchboard_harness_contracts::{
    DispatchAuthorization, ProviderSettingKind, ReservedWorkReply, SettingValueId, SteerIdlePolicy,
    TurnId,
};

pub(crate) enum Work {
    Input {
        auth: DispatchAuthorization,
        turn: TurnId,
        kind: InputKind,
        input: Vec<Value>,
        reply: ReservedWorkReply,
    },
    SetSetting {
        auth: DispatchAuthorization,
        kind: ProviderSettingKind,
        value: SettingValueId,
        reply: ReservedWorkReply,
    },
    Compact {
        auth: DispatchAuthorization,
        turn: TurnId,
        reply: ReservedWorkReply,
    },
    Interrupt(TurnId),
}
#[derive(Clone, Copy)]
pub(crate) enum InputKind {
    Prompt,
    Steer(SteerIdlePolicy),
}
