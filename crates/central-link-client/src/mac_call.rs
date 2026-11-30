//! Handed-over Central-to-Mac calls and their connection-scoped, one-use answers.

use std::{
    future::Future,
    pin::Pin,
    task::{Context, Poll},
};

use central_link_protocol::{
    LinkCallRefusal, MacCall, MacCallAddress, MacCallReply, TypedCallResult,
};
use tokio::sync::oneshot;

use crate::RegisteredConnection;

/// What a handler submits through its one-use answer.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum MacCallResponse {
    Answered(Box<MacCallReply>),
    Refused(LinkCallRefusal),
}

/// What the connection's handler table observes for a handed-over call.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum MacCallOutcome {
    Answered(Box<MacCallReply>),
    Refused(LinkCallRefusal),
    Dropped,
}

/// Why a handler's one-use answer could not be accepted.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum MacCallAnswerError {
    #[error("reply kind or target does not match the incoming Mac call")]
    ReplyMismatch,
    #[error("the connection that received the Mac call has ended")]
    ConnectionClosed,
}

/// A Central-to-Mac call handed over on one registered connection.
pub struct IncomingMacCall {
    pub connection: RegisteredConnection,
    pub request: Box<MacCall>,
    pub answer: MacCallAnswer,
}

impl IncomingMacCall {
    /// Pair an incoming call with its address-checked one-use answer and receiving end.
    #[must_use]
    pub fn pair(
        connection: RegisteredConnection,
        request: Box<MacCall>,
    ) -> (Self, MacCallAnswerReceiver) {
        let expected = MacCallAddress::from(request.as_ref());
        let (sender, receiver) = oneshot::channel();
        (
            Self {
                connection,
                request,
                answer: MacCallAnswer { expected, sender },
            },
            MacCallAnswerReceiver { receiver },
        )
    }
}

/// One-use answer handle pinned to the incoming call's address and connection.
pub struct MacCallAnswer {
    expected: MacCallAddress,
    sender: oneshot::Sender<MacCallResponse>,
}

impl MacCallAnswer {
    /// Send a typed reply. A reply whose kind or target does not match the incoming
    /// call is rejected with `ReplyMismatch` and counts as dropped by the handler.
    pub fn answer(self, reply: MacCallReply) -> Result<(), MacCallAnswerError> {
        let candidate = TypedCallResult::Answered { reply };
        if !self.expected.matches_reply(&candidate) {
            return Err(MacCallAnswerError::ReplyMismatch);
        }
        let TypedCallResult::Answered { reply } = candidate else {
            return Err(MacCallAnswerError::ReplyMismatch);
        };
        self.sender
            .send(MacCallResponse::Answered(Box::new(reply)))
            .map_err(|_| MacCallAnswerError::ConnectionClosed)
    }

    /// Refuse this call with one of the wire protocol's refusal reasons.
    pub fn refuse(self, reason: LinkCallRefusal) -> Result<(), MacCallAnswerError> {
        self.sender
            .send(MacCallResponse::Refused(reason))
            .map_err(|_| MacCallAnswerError::ConnectionClosed)
    }

    /// Whether the connection that received this call is still accepting its answer.
    #[must_use]
    pub fn is_connection_open(&self) -> bool {
        !self.sender.is_closed()
    }

    /// Resolves when the connection that received this call ends and drops its table.
    pub async fn closed(&mut self) {
        self.sender.closed().await;
    }
}

/// Connection-owned receiving end of a handed-over `MacCallAnswer`.
pub struct MacCallAnswerReceiver {
    receiver: oneshot::Receiver<MacCallResponse>,
}

impl MacCallAnswerReceiver {
    /// Non-blocking observation of the handler's decision or drop.
    pub fn try_recv(&mut self) -> Option<MacCallOutcome> {
        match self.receiver.try_recv() {
            Ok(MacCallResponse::Answered(reply)) => Some(MacCallOutcome::Answered(reply)),
            Ok(MacCallResponse::Refused(reason)) => Some(MacCallOutcome::Refused(reason)),
            Err(oneshot::error::TryRecvError::Closed) => Some(MacCallOutcome::Dropped),
            Err(oneshot::error::TryRecvError::Empty) => None,
        }
    }

    /// Poll for the handler's decision or drop, registering the task waker when pending.
    pub fn poll_outcome(&mut self, cx: &mut Context<'_>) -> Poll<MacCallOutcome> {
        match Pin::new(&mut self.receiver).poll(cx) {
            Poll::Ready(Ok(MacCallResponse::Answered(reply))) => {
                Poll::Ready(MacCallOutcome::Answered(reply))
            }
            Poll::Ready(Ok(MacCallResponse::Refused(reason))) => {
                Poll::Ready(MacCallOutcome::Refused(reason))
            }
            Poll::Ready(Err(_)) => Poll::Ready(MacCallOutcome::Dropped),
            Poll::Pending => Poll::Pending,
        }
    }
}

#[cfg(test)]
#[path = "mac_call_test.rs"]
mod tests;
