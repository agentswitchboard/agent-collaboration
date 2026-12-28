//! Declarations for admitted replies and backpressured observations.

use std::{future::Future, pin::Pin};

/// The writer reports why it could not reserve room.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WriterState {
    Full,
    Stopped,
}

/// An exact, single-use reply. Dropping it sends nothing. A live receiver
/// always has room, but shutdown may still precede observation.
pub trait ReservedReply<Reply>: Send {
    /// A resource needed only until the owner stops waiting. Dropping the
    /// resource must not prevent delivery of a late answer.
    fn hold_while_waiting(&self, _guard: Box<dyn Send>) {}

    fn send(self: Box<Self>, reply: Reply);
}

/// Only the end of the owner's task can prevent a reply reservation.
pub enum ReplyAdmission<Reply> {
    Reserved(Box<dyn ReservedReply<Reply>>),
    OwnerStopped,
}

/// The event port reports why it did not enqueue an observation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EventRefusal {
    Retired,
    Stopped,
}

/// An event producer sends observations under the scope bound by the receiver.
///
/// Success means the receiver's ingress accepted the event. Retirement can stop
/// an outstanding send, and an already enqueued observation remains ordered.
pub trait EventPort<Event>: Send + Sync {
    fn send<'a>(&'a self, event: Event) -> EventSendFuture<'a>
    where
        Event: 'a;
}

/// An event producer receives this standard future from a backpressured send.
pub type EventSendFuture<'a> = Pin<Box<dyn Future<Output = Result<(), EventRefusal>> + Send + 'a>>;
