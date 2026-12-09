//! The Router's subscription to Central's ticket authority feed (`sessions/DEL-23`, R58).
//!
//! When the Host supplies a [`TicketAuthoritySink`], the driver opens one sync session on every
//! registered connection, right after it announces its Mac calls, and hands the sink every frame
//! of that session. Every way a connection ends tells the sink first, so it fences reads before
//! anything else can run.
//!
//! Central refusing the session (`Unavailable` while it holds no ticket custody, or
//! `NotPermitted`) is an answer, not a broken connection: the sink receives the refusal and
//! stays fenced, and the connection keeps carrying messages, calls and registrations. Reads stay
//! fenced until a later connection's session is ready. Any other frame the sink cannot apply,
//! a frame for another session, or one that arrives with no sink replaces the connection, and
//! the next connection opens a fresh session.

use central_link_protocol::ticket_authority_feed::TicketAuthorityFeedFrame;
use workspace_ids::TicketAuthoritySyncId;

/// The Host's receiver of the ticket authority feed.
pub trait TicketAuthoritySink: Send + Sync {
    /// A new session opened on a fresh connection; reads stay fenced until it is ready.
    fn begin(&self, sync_id: TicketAuthoritySyncId);
    /// The connection carrying the session ended or lost its authority: fence every read.
    fn link_lost(&self);
    /// One frame of the current session. `false` means the session cannot continue: the sink is
    /// fenced, and the link replaces the connection unless the frame is Central's refusal.
    fn receive(&self, frame: TicketAuthorityFeedFrame) -> bool;
}
