//! The pure wake timing, expiry and life-state vocabulary jobs share with the automation
//! rules, re-exported so Central jobs reach it through the workspace model.
pub use agent_automation::{
    DeliveryId, ExpiryRule, FinishReason, OccurrenceId, TimingError, TimingRule, WakeState,
};
