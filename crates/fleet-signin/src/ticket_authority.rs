//! The receiving side of Central's ticket authority (`sessions/DEL-23`, R58): the table of keys
//! and fences, the sync state machine that builds it from the feed, and ticket admission that
//! turns a verified ticket into a session read principal. The Router and the daemon share it.

mod authority_ids;
mod authority_table;
mod feed_receiver;
mod ticket_admission;

pub use authority_ids::{InvalidFeedIdentity, ticket_id_bytes, ticket_id_text, wire_person};
pub use authority_table::{
    AllowanceFloor, AuthorityTableError, MembershipFloor, RevisionFloor, TicketAuthorityTable,
};
pub use feed_receiver::{FeedReception, FeedResyncCause, FeedStatus, TicketAuthorityFeed};
pub use ticket_admission::{
    AdmittedTicket, FeedBinding, TicketAdmissionRefusal, WorkspaceDenial, verify_ticket_signature,
};
