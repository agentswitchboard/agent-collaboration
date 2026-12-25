//! Mac message custody policy. The machine core store owns durable records.

mod board_notice_handover;
mod custody_admission;
pub mod custody_link;
pub mod custody_operator;
mod custody_run_group;
pub mod custody_status;
pub mod custody_submission;
pub mod custody_task;
mod custody_turn_waits;
pub mod fallback_nudge;
pub mod flush_clock;
pub mod flush_marks;
pub mod handover;
pub mod handover_notice;
mod handover_task;
mod inbox_error;
pub mod inbox_read;
mod offer_taker;
pub mod outbox_dispatch {
    pub use crate::custody_link::outbox_driver::{
        AppliedSenderNotice, BatchDispatchError, FlushReport, FlushedWriteAnswer, OutboxDispatcher,
        PreparedFlush, PreparedWriteBatch,
    };
}
pub mod outbox_flush {
    pub use crate::custody_link::outbox_driver::{
        FlushEffect, FlushEvent, FlushTransitionError, OutboxFlushState, transition,
    };
}
pub mod message_waits;
mod outbox_settlement_map;
mod outbox_wire;
pub mod outcome_digest;
pub mod outcome_summary;
pub mod session_proof;
pub mod outbox_work {
    pub use crate::custody_link::outbox_driver::{FlushSelection, OutboxWork, OutboxWorkError};
}
pub mod receipt_delivery;
pub mod recipient_inbox;
pub mod recipient_sessions;
pub mod wake_handover;
