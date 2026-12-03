//! Poll incoming frames, lease results, commands, work calls, and Mac-call replies in order.

use std::{
    future::{Future, pending, poll_fn},
    pin::pin,
    task::Poll,
};

use central_link_client::ConnectionAttempt;
use futures_util::{FutureExt, Stream, StreamExt};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::{Error as WebSocketError, Message};

use crate::{
    admitted_lane_socket::{EventPermit, ReadAdmission},
    central_call_lane::CentralCallHandle,
    lease_source::{LeaseFailure, LeaseFuture, LinkLease},
    link_lane::LaneRequest,
    mac_call_lane::MacCallTable,
};

pub(super) enum SocketInput<Binding> {
    Retire,
    Timer,
    Frame(Option<Result<Message, WebSocketError>>, Option<EventPermit>),
    EventSpace,
    Lease(Result<LinkLease<Binding>, LeaseFailure>),
    Command(LaneRequest),
    Call,
    MacCallReply,
    MacCallDropped,
}

#[derive(Clone, Copy)]
pub(super) enum SocketPriority {
    ReadFrame,
    AcquireLease,
    AcceptCommand,
    AcceptCall,
    WriteMacCallReply,
}

#[expect(
    clippy::too_many_arguments,
    reason = "Poll the socket's rotating inputs and dropped-answer signal together."
)]
pub(super) async fn next_socket_input<Binding>(
    socket: &mut (impl Stream<Item = Result<Message, WebSocketError>> + Unpin),
    acquisition: &mut Option<LeaseFuture<'_, Binding>>,
    commands: &mut mpsc::Receiver<LaneRequest>,
    can_offer: bool,
    read_admission: ReadAdmission,
    priority: SocketPriority,
    calls: Option<(&CentralCallHandle, &ConnectionAttempt)>,
    mac_calls: &mut MacCallTable,
    can_write_mac_reply: bool,
) -> SocketInput<Binding> {
    let mut reading = pin!(read_socket(socket, read_admission));
    let mut leasing = pin!(acquire_if_pending(acquisition).map(SocketInput::Lease));
    let mut command = pin!(receive_command(commands, can_offer).map(SocketInput::Command));
    let mut call = pin!(wait_for_call(calls));
    let order = match priority {
        SocketPriority::ReadFrame => [0, 1, 2, 3, 4],
        SocketPriority::AcquireLease => [1, 2, 3, 4, 0],
        SocketPriority::AcceptCommand => [2, 3, 4, 0, 1],
        SocketPriority::AcceptCall => [3, 4, 0, 1, 2],
        SocketPriority::WriteMacCallReply => [4, 0, 1, 2, 3],
    };
    poll_fn(|cx| {
        mac_calls.poll_receivers(cx);
        if mac_calls.has_dropped() {
            return Poll::Ready(SocketInput::MacCallDropped);
        }
        for slot in order {
            let poll = match slot {
                0 => reading.as_mut().poll(cx),
                1 => leasing.as_mut().poll(cx),
                2 => command.as_mut().poll(cx),
                3 => call.as_mut().poll(cx),
                4 if can_write_mac_reply && mac_calls.has_ready_answer() => {
                    Poll::Ready(SocketInput::MacCallReply)
                }
                _ => Poll::Pending,
            };
            if let Poll::Ready(output) = poll {
                return Poll::Ready(output);
            }
        }
        Poll::Pending
    })
    .await
}

async fn wait_for_call<Binding>(
    calls: Option<(&CentralCallHandle, &ConnectionAttempt)>,
) -> SocketInput<Binding> {
    match calls {
        Some((lane, attempt)) => lane.ready_to_write(attempt).await,
        None => pending().await,
    }
    SocketInput::Call
}

async fn read_socket<Binding>(
    socket: &mut (impl Stream<Item = Result<Message, WebSocketError>> + Unpin),
    admission: ReadAdmission,
) -> SocketInput<Binding> {
    match admission {
        ReadAdmission::AwaitingWelcome => SocketInput::Frame(socket.next().await, None),
        ReadAdmission::Admitted(events) => match events.reserve_owned().await {
            Ok(permit) => SocketInput::Frame(socket.next().await, Some(permit)),
            Err(_) => SocketInput::Frame(None, None),
        },
        ReadAdmission::AwaitingEventSpace { events, slots } => {
            match events.reserve_many(slots).await {
                Ok(_) => SocketInput::EventSpace,
                Err(_) => SocketInput::Frame(None, None),
            }
        }
    }
}

async fn receive_command(
    commands: &mut mpsc::Receiver<LaneRequest>,
    can_offer: bool,
) -> LaneRequest {
    if can_offer && let Some(command) = commands.recv().await {
        return command;
    }
    pending().await
}

async fn acquire_if_pending<Binding>(
    acquisition: &mut Option<LeaseFuture<'_, Binding>>,
) -> Result<LinkLease<Binding>, LeaseFailure> {
    match acquisition {
        Some(future) => future.await,
        None => pending().await,
    }
}
