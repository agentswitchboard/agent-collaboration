#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Notifies a delegate helper's parent session when a helper turn ends (T-0286).

mod turn_notice_decision;
mod turn_notice_ports;
mod turn_notice_worker;

pub use turn_notice_decision::{
    HelperNoticeDecision, HelperTurnEndedCandidate, HelperTurnTracker, decide_notice,
    format_helper_turn_notice, helper_turn_request_id, outcome_phrase,
};
pub use turn_notice_ports::{
    HelperParentLookup, HelperParentResolution, HelperTurnFact, HelperTurnNoticePorts,
    HelperTurnNoticeWrite, HelperTurnOutcome, NotifierFuture,
};
pub use turn_notice_worker::{HelperTurnNotifier, HelperTurnNotifierInbox, HelperTurnNotifierTask};
