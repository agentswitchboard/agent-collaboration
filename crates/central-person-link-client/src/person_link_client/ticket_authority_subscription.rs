//! The daemon's subscription to Central's ticket authority feed for one target machine
//! (`sessions/DEL-23`, R58).
//!
//! One subscription owns one authenticated person link of its own, apart from the call link:
//! it names a fresh sync session, tells the sink, asks Central for the `(person, target
//! machine)` feed, and hands the sink every frame of that session. The sink is fenced the
//! moment the session is named and again the moment the link ends, however it ends: a close,
//! a socket error, a frame the sink cannot apply, or the subscription being dropped, in which
//! case the sink is fenced before the drop returns. A new
//! subscription on a new link is a fresh authenticated resync. The process that keeps one
//! open per target machine belongs to the daemon (`gw/DEL-08`).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use central_link_protocol::ticket_authority_feed::SubscribeTicketAuthority;
use switchboard_central_link::ticket_authority_lane::TicketAuthoritySink;
use tokio::task::JoinHandle;
use workspace_ids::{MachineId, TicketAuthoritySyncId};

use super::{CALL_BUDGET, PersonLinkClient};
use crate::person_socket::{
    PersonSocket, receive_ticket_authority_frame, send_ticket_authority_subscription,
};
use crate::{PersonLinkError, clock_uuid};

/// Why a subscription's link ended. The sink is fenced in every case.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TicketAuthoritySubscriptionEnd {
    /// Central closed the link or the socket failed.
    LinkClosed(PersonLinkError),
    /// Central refused the session, or the sink could not apply a frame; a new subscription
    /// resyncs.
    SessionEnded,
}

/// One live ticket authority feed on its own person link. Dropping it fences the sink before
/// the drop returns, then closes the link.
pub struct PersonTicketAuthoritySubscription {
    sync_id: TicketAuthoritySyncId,
    task: JoinHandle<TicketAuthoritySubscriptionEnd>,
    fence: Arc<SinkFence>,
}

impl PersonTicketAuthoritySubscription {
    /// The sync session this subscription opened.
    #[must_use]
    pub fn sync_id(&self) -> &TicketAuthoritySyncId {
        &self.sync_id
    }

    /// Whether the link has ended; the daemon then opens a new subscription to resync.
    #[must_use]
    pub fn has_ended(&self) -> bool {
        self.task.is_finished()
    }

    /// Waits until the link ends, and says why.
    pub async fn ended(&mut self) -> TicketAuthoritySubscriptionEnd {
        (&mut self.task)
            .await
            .unwrap_or(TicketAuthoritySubscriptionEnd::SessionEnded)
    }
}

impl Drop for PersonTicketAuthoritySubscription {
    fn drop(&mut self) {
        // The reading task is only asked to stop here; its own fence runs whenever the runtime
        // drops it. The sink must be fenced now, so the drop fences it itself.
        self.fence.fire();
        self.task.abort();
    }
}

/// The one loss of a subscription's link, told to its sink exactly once: by whichever comes
/// first of the subscription's drop and the reading task's end. A later firing does nothing,
/// so a task that settles after its subscription was dropped never fences a newer session the
/// sink has begun since.
struct SinkFence {
    sink: Arc<dyn TicketAuthoritySink>,
    fired: AtomicBool,
}

impl SinkFence {
    fn fire(&self) {
        if !self.fired.swap(true, Ordering::SeqCst) {
            self.sink.link_lost();
        }
    }
}

/// Fires the fence when the reading task ends or is dropped mid-read, and when opening fails.
struct FenceOnEnd(Arc<SinkFence>);

impl Drop for FenceOnEnd {
    fn drop(&mut self) {
        self.0.fire();
    }
}

impl PersonLinkClient {
    /// Opens a person link of its own and subscribes it to the ticket authority feed for
    /// `target_machine`, handing every frame of the session to `sink`.
    ///
    /// # Errors
    ///
    /// The link could not be authenticated, opened or written before the call budget; the sink
    /// is fenced.
    pub async fn subscribe_ticket_authority(
        &self,
        target_machine: MachineId,
        sink: Arc<dyn TicketAuthoritySink>,
    ) -> Result<PersonTicketAuthoritySubscription, PersonLinkError> {
        let deadline = self.clock.monotonic_now().after(CALL_BUDGET);
        let sync_id =
            TicketAuthoritySyncId::try_from(clock_uuid(self.clock.now().unix_millis()).to_string())
                .map_err(|_| PersonLinkError::RequestId)?;
        let shared_fence = Arc::new(SinkFence {
            sink: Arc::clone(&sink),
            fired: AtomicBool::new(false),
        });
        let fence = FenceOnEnd(Arc::clone(&shared_fence));
        let mut socket = self.open_socket(deadline).await?;
        sink.begin(sync_id.clone());
        send_ticket_authority_subscription(
            &mut socket,
            SubscribeTicketAuthority {
                sync_id: sync_id.clone(),
                target_machine_id: target_machine,
            },
        )
        .await?;
        let task = tokio::spawn(read_feed(socket, sync_id.clone(), sink, fence));
        Ok(PersonTicketAuthoritySubscription {
            sync_id,
            task,
            fence: shared_fence,
        })
    }
}

/// Applies the session's frames until the link ends; `fence` fences the sink on the way out.
async fn read_feed(
    mut socket: PersonSocket,
    sync_id: TicketAuthoritySyncId,
    sink: Arc<dyn TicketAuthoritySink>,
    fence: FenceOnEnd,
) -> TicketAuthoritySubscriptionEnd {
    let _fence = fence;
    loop {
        let frame = match receive_ticket_authority_frame(&mut socket).await {
            Ok(frame) => frame,
            Err(error) => return TicketAuthoritySubscriptionEnd::LinkClosed(error),
        };
        if *frame.sync_id() != sync_id {
            continue;
        }
        if !sink.receive(frame) {
            return TicketAuthoritySubscriptionEnd::SessionEnded;
        }
    }
}
