//! The ticket authority sessions open on this Durable Object's sockets (`sessions/DEL-23`, plan §3).
//!
//! Sessions live in memory beside their socket, keyed by its physical tag. The runtime's feed
//! observer marks the feed wanted and schedules one drain; the drain advances every session
//! under the registry lock until no wake is pending, so a wake during an open or a drain is
//! never lost, and a session reads the durable log after its own cursor, so a late or repeated
//! wake changes nothing.
//!
//! Hibernation drops memory and keeps sockets. Each socket that opens a session therefore
//! carries a mark in its hibernation attachment, written before the session opens, and the
//! first runtime after a cold start closes every marked socket: its subscriber goes
//! unavailable and resyncs on a new link. A revocation commits only inside an event that
//! first builds that runtime, so no marked socket outlives a commit its session did not see.

use super::{
    CentralObject, OrgRuntime,
    workspace_link_text::write_central_text,
    workspace_pending_mac_calls::PendingMacCalls,
    workspace_person_socket::{is_person_socket, person_ticket_feed_marked},
    workspace_socket_attachment::{SocketAttachment, socket_open, socket_tag},
};
use central_link_protocol::ticket_authority_feed::{
    SubscribeTicketAuthority, TicketAuthorityFeedFrame, TicketAuthorityRefusal,
    TicketAuthorityRefused,
};
use central_link_protocol::{DataFrame, LinkFrame, encode_central_egress};
use collaboration_central_core::ticket_authority_feed::{
    SessionOpenFailure, TicketAuthorityScope, TicketAuthoritySyncSession,
};
use futures_util::lock::Mutex;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock, Weak};
use worker::send::SendWrapper;
use worker::{State, WebSocket};
use workspace_ids::TicketAuthoritySyncId;

/// Most sessions one socket holds: a daemon reads a handful of machines at once.
const MAX_SESSIONS_PER_SOCKET: usize = 16;

/// The close a subscriber reconnects after; its feed is unavailable until it resyncs.
const FEED_LOST_CODE: u16 = 1011;

pub(super) struct WorkerTicketFeeds {
    state: Arc<SendWrapper<State>>,
    pending: PendingMacCalls,
    runtime: OnceLock<Weak<OrgRuntime>>,
    sessions: Mutex<BTreeMap<String, Vec<TicketAuthoritySyncSession>>>,
    advance_wanted: AtomicBool,
}

impl WorkerTicketFeeds {
    pub(super) fn new(state: Arc<SendWrapper<State>>, pending: PendingMacCalls) -> Arc<Self> {
        Arc::new(Self {
            state,
            pending,
            runtime: OnceLock::new(),
            sessions: Mutex::new(BTreeMap::new()),
            advance_wanted: AtomicBool::new(false),
        })
    }

    pub(super) fn install_runtime(&self, runtime: &Arc<OrgRuntime>) {
        let _ = self.runtime.set(Arc::downgrade(runtime));
    }

    /// The runtime's revocation feed observer.
    pub(super) fn observer(self: &Arc<Self>) -> Arc<dyn Fn() + Send + Sync> {
        let feeds = Arc::clone(self);
        Arc::new(move || feeds.wake())
    }

    fn wake(self: &Arc<Self>) {
        self.advance_wanted.store(true, Ordering::SeqCst);
        let feeds = Arc::clone(self);
        self.state.wait_until(async move { feeds.drain().await });
    }

    async fn drain(&self) {
        let mut sessions = self.sessions.lock().await;
        while self.advance_wanted.swap(false, Ordering::SeqCst) {
            let Some(runtime) = self.runtime.get().and_then(Weak::upgrade) else {
                return;
            };
            let tags: Vec<String> = sessions.keys().cloned().collect();
            for tag in tags {
                let socket = self
                    .state
                    .get_websockets_with_tag(&tag)
                    .into_iter()
                    .find(socket_open);
                let (Some(socket), Some(open)) = (socket, sessions.get_mut(&tag)) else {
                    sessions.remove(&tag);
                    continue;
                };
                let mut frames = Vec::new();
                let mut readable = true;
                for session in open.iter_mut() {
                    match runtime.advance_ticket_authority_session(session).await {
                        Ok(pushes) => frames.extend(pushes),
                        Err(_) => {
                            readable = false;
                            break;
                        }
                    }
                }
                if !readable || write_frames(&socket, frames).is_err() {
                    sessions.remove(&tag);
                    let _ = self.pending.close(
                        &self.state,
                        &socket,
                        FEED_LOST_CODE,
                        Some("ticket authority unavailable"),
                    );
                }
            }
        }
    }

    /// Opens a session on `socket` and writes its frames through `Ready`. `mark` records the
    /// session in the socket's hibernation attachment before anything is read.
    pub(super) async fn open(
        &self,
        runtime: &OrgRuntime,
        socket: &WebSocket,
        mark: impl FnOnce() -> worker::Result<()>,
        sync_id: TicketAuthoritySyncId,
        scope: TicketAuthorityScope,
    ) -> worker::Result<()> {
        let Some(tag) = socket_tag(&self.state, socket) else {
            return write_frames_raw(
                socket,
                refused(sync_id, TicketAuthorityRefusal::Unavailable {}),
            );
        };
        let mut sessions = self.sessions.lock().await;
        let open = sessions.entry(tag).or_default();
        if open.len() >= MAX_SESSIONS_PER_SOCKET
            || open.iter().any(|session| session.sync_id() == &sync_id)
        {
            return write_frames_raw(
                socket,
                refused(sync_id, TicketAuthorityRefusal::NotPermitted {}),
            );
        }
        if mark().is_err() {
            return write_frames_raw(
                socket,
                refused(sync_id, TicketAuthorityRefusal::Unavailable {}),
            );
        }
        match runtime
            .open_ticket_authority_session(sync_id.clone(), scope)
            .await
        {
            Ok((session, frames)) => {
                open.push(session);
                write_frames(socket, frames)
            }
            Err(SessionOpenFailure::Refused(reason)) => {
                write_frames_raw(socket, refused(sync_id, reason))
            }
            Err(SessionOpenFailure::Store(_)) => write_frames_raw(
                socket,
                refused(sync_id, TicketAuthorityRefusal::Unavailable {}),
            ),
        }
    }
}

impl CentralObject {
    /// A Router subscribes for its own machine only.
    pub(super) async fn subscribe_machine_ticket_authority(
        &self,
        socket: &WebSocket,
        subscribe: SubscribeTicketAuthority,
    ) -> worker::Result<()> {
        let authority = match SocketAttachment::read(socket) {
            Ok(Some(attachment)) => attachment.authority,
            _ => return self.close_machine_link(socket, 1008, Some("connection identity missing")),
        };
        let organization = authority.organization_id().clone();
        if self.check_physical_organization(&organization).is_err() {
            return self.close_machine_link(socket, 1008, Some("connection organization mismatch"));
        }
        let runtime = self.runtime(organization).await?;
        if &subscribe.target_machine_id != authority.machine_id() {
            return write_frames_raw(
                socket,
                refused(subscribe.sync_id, TicketAuthorityRefusal::NotPermitted {}),
            );
        }
        self.ticket_feeds
            .open(
                &runtime,
                socket,
                || SocketAttachment::mark_ticket_feed(socket),
                subscribe.sync_id,
                TicketAuthorityScope::Machine {
                    machine: subscribe.target_machine_id,
                },
            )
            .await
    }
}

/// Closes every socket a previous instance opened a session on; see the module note.
pub(super) fn close_marked_after_cold_start(state: &State, pending: &PendingMacCalls) {
    for socket in state.get_websockets().into_iter().filter(socket_open) {
        let marked = if is_person_socket(state, &socket).unwrap_or(false) {
            person_ticket_feed_marked(&socket)
        } else {
            matches!(
                SocketAttachment::read(&socket),
                Ok(Some(attachment)) if attachment.ticket_feed_open
            )
        };
        if marked {
            let _ = pending.close(
                state,
                &socket,
                FEED_LOST_CODE,
                Some("ticket authority resync"),
            );
        }
    }
}

fn refused(sync_id: TicketAuthoritySyncId, reason: TicketAuthorityRefusal) -> Vec<LinkFrame> {
    vec![LinkFrame::Data(DataFrame::TicketAuthorityRefused(
        TicketAuthorityRefused { sync_id, reason },
    ))]
}

fn write_frames(socket: &WebSocket, frames: Vec<TicketAuthorityFeedFrame>) -> worker::Result<()> {
    write_frames_raw(
        socket,
        frames
            .into_iter()
            .map(|frame| LinkFrame::Data(frame.into_data_frame()))
            .collect(),
    )
}

fn write_frames_raw(socket: &WebSocket, frames: Vec<LinkFrame>) -> worker::Result<()> {
    for frame in frames {
        let text = encode_central_egress(&frame)
            .map_err(|error| worker::Error::RustError(error.to_string()))?;
        write_central_text(socket, text)?;
    }
    Ok(())
}
