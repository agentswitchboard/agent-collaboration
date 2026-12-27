//! The ticket authority sessions open on this Durable Object's sockets (`sessions/DEL-23`, plan §3).
//!
//! Sessions live in memory beside their socket, keyed by its physical tag. The runtime's feed
//! observer marks the feed wanted and schedules one drain; the drain advances every session
//! under the registry lock until no wake is pending, so a wake during an open or a drain is
//! never lost, and a session reads the durable log after its own cursor, so a late or repeated
//! wake changes nothing.
//!
//! Hibernation keeps a bounded cursor per session on the socket. Rebuild the scope and
//! drain pending commits before the first request can dispatch on a restored connection.

use super::{
    CentralObject, OrgRuntime,
    workspace_link_text::write_central_text,
    workspace_pending_mac_calls::PendingMacCalls,
    workspace_person_socket::{
        is_person_socket, person_ticket_feed_state, save_person_ticket_feeds,
    },
    workspace_socket_attachment::{
        SocketAttachment, SocketTicketFeedState, socket_open, socket_tag,
    },
};
use central_link_protocol::ticket_authority_feed::{
    SubscribeTicketAuthority, TicketAuthorityFeedFrame, TicketAuthorityRefusal,
    TicketAuthorityRefused,
};
use central_link_protocol::{DataFrame, EgressReader, LinkFrame, encode_central_egress};
use collaboration_central_core::ticket_authority_feed::{
    PersistedTicketFeedCursor, SessionOpenFailure, TicketAuthorityScope, TicketAuthoritySyncSession,
};
use futures_util::lock::Mutex;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock, Weak};
use worker::send::SendWrapper;
use worker::{State, WebSocket};
use workspace_ids::TicketAuthoritySyncId;

/// The close a subscriber reconnects after; its feed is unavailable until it resyncs.
const FEED_LOST_CODE: u16 = 1011;

fn read_ticket_feed_state(state: &State, socket: &WebSocket) -> SocketTicketFeedState {
    match is_person_socket(state, socket) {
        Ok(true) => person_ticket_feed_state(socket),
        Ok(false) => match SocketAttachment::read(socket) {
            Ok(Some(record)) => SocketTicketFeedState::for_machine(record),
            _ => SocketTicketFeedState::Invalid,
        },
        Err(_) => SocketTicketFeedState::Invalid,
    }
}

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

    fn close_feed(&self, socket: &WebSocket, reason: &str) {
        let _ = self
            .pending
            .close(&self.state, socket, FEED_LOST_CODE, Some(reason));
    }

    fn persist(
        &self,
        socket: &WebSocket,
        cursors: Vec<PersistedTicketFeedCursor>,
    ) -> worker::Result<()> {
        if is_person_socket(&self.state, socket)? {
            save_person_ticket_feeds(socket, cursors)
        } else {
            SocketAttachment::save_ticket_feeds(socket, cursors)
        }
    }

    fn egress_reader(&self, socket: &WebSocket) -> worker::Result<EgressReader> {
        if is_person_socket(&self.state, socket)? {
            Ok(EgressReader::Person)
        } else {
            let vocabulary = SocketAttachment::read(socket)?
                .ok_or_else(|| worker::Error::RustError("connection identity missing".to_owned()))?
                .mac_vocabulary;
            Ok(EgressReader::Mac(vocabulary))
        }
    }

    pub(super) async fn rehydrate_after_cold_start(&self, runtime: &OrgRuntime) {
        let mut sessions = self.sessions.lock().await;
        let mut needs_drain = false;
        'sockets: for socket in self.state.get_websockets().into_iter().filter(socket_open) {
            let Some(tag) = socket_tag(&self.state, &socket) else {
                self.close_feed(&socket, "ticket authority resync");
                continue;
            };
            let cursors = match read_ticket_feed_state(&self.state, &socket) {
                SocketTicketFeedState::None => continue,
                SocketTicketFeedState::LegacyUnpersisted | SocketTicketFeedState::Invalid => {
                    self.close_feed(&socket, "ticket authority resync");
                    continue;
                }
                SocketTicketFeedState::Persisted(cursors) => cursors,
            };
            let mut restored = Vec::with_capacity(cursors.len());
            for cursor in cursors {
                let Ok(session) = runtime.rehydrate_ticket_authority_session(cursor).await else {
                    self.close_feed(&socket, "ticket authority resync");
                    continue 'sockets;
                };
                restored.push(session);
            }
            sessions.insert(tag, restored);
            needs_drain = true;
        }
        drop(sessions);
        if needs_drain {
            self.advance_wanted.store(true, Ordering::SeqCst);
            self.drain().await;
        }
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
                let before: Vec<_> = open
                    .iter()
                    .map(TicketAuthoritySyncSession::persisted_cursor)
                    .collect();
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
                let after: Vec<_> = open
                    .iter()
                    .map(TicketAuthoritySyncSession::persisted_cursor)
                    .collect();
                if readable && frames.is_empty() && before == after {
                    continue;
                }
                let reader = self.egress_reader(&socket);
                if !readable
                    || self.persist(&socket, after).is_err()
                    || reader
                        .and_then(|reader| write_frames(&socket, frames, reader))
                        .is_err()
                {
                    sessions.remove(&tag);
                    self.close_feed(&socket, "ticket authority unavailable");
                }
            }
        }
    }

    /// Persist the candidate set before publishing any part of the new session.
    pub(super) async fn open(
        &self,
        runtime: &OrgRuntime,
        socket: &WebSocket,
        sync_id: TicketAuthoritySyncId,
        scope: TicketAuthorityScope,
    ) -> worker::Result<()> {
        let reader = self.egress_reader(socket)?;
        let mut sessions = self.sessions.lock().await;
        let Some(tag) = socket_tag(&self.state, socket) else {
            return write_frames_raw(
                socket,
                refused(sync_id, TicketAuthorityRefusal::Unavailable {}),
                reader,
            );
        };
        let open = sessions.get(&tag).map_or(&[][..], Vec::as_slice);
        if open.len() >= scope.max_sessions_per_socket()
            || open.iter().any(|session| session.sync_id() == &sync_id)
        {
            return write_frames_raw(
                socket,
                refused(sync_id, TicketAuthorityRefusal::NotPermitted {}),
                reader,
            );
        }
        match runtime
            .open_ticket_authority_session(sync_id.clone(), scope)
            .await
        {
            Ok((session, frames)) => {
                let cursors = open
                    .iter()
                    .chain(std::iter::once(&session))
                    .map(TicketAuthoritySyncSession::persisted_cursor)
                    .collect();
                if self.persist(socket, cursors).is_err() {
                    return write_frames_raw(
                        socket,
                        refused(sync_id, TicketAuthorityRefusal::Unavailable {}),
                        reader,
                    );
                }
                sessions.entry(tag.clone()).or_default().push(session);
                if write_frames(socket, frames, reader).is_err() {
                    sessions.remove(&tag);
                    self.close_feed(socket, "ticket authority unavailable");
                }
                Ok(())
            }
            Err(SessionOpenFailure::Refused(reason)) => {
                write_frames_raw(socket, refused(sync_id, reason), reader)
            }
            Err(SessionOpenFailure::Store(_)) => write_frames_raw(
                socket,
                refused(sync_id, TicketAuthorityRefusal::Unavailable {}),
                reader,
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
        let (authority, vocabulary) = match SocketAttachment::read(socket) {
            Ok(Some(record)) => (record.authority, record.mac_vocabulary),
            _ => return self.close_machine_link(socket, 1008, Some("connection identity missing")),
        };
        let organization = authority.organization_id().clone();
        if self.check_physical_organization(&organization).is_err() {
            return self.close_machine_link(socket, 1008, Some("connection organization mismatch"));
        }
        let runtime = self.runtime(organization).await?;
        if !socket_open(socket) {
            return Ok(());
        }
        if &subscribe.target_machine_id != authority.machine_id() {
            return write_frames_raw(
                socket,
                refused(subscribe.sync_id, TicketAuthorityRefusal::NotPermitted {}),
                EgressReader::Mac(vocabulary),
            );
        }
        self.ticket_feeds
            .open(
                &runtime,
                socket,
                subscribe.sync_id,
                TicketAuthorityScope::Machine {
                    machine: subscribe.target_machine_id,
                },
            )
            .await
    }
}

fn refused(sync_id: TicketAuthoritySyncId, reason: TicketAuthorityRefusal) -> Vec<LinkFrame> {
    vec![LinkFrame::Data(DataFrame::TicketAuthorityRefused(
        TicketAuthorityRefused { sync_id, reason },
    ))]
}

fn write_frames(
    socket: &WebSocket,
    frames: Vec<TicketAuthorityFeedFrame>,
    reader: EgressReader,
) -> worker::Result<()> {
    write_frames_raw(
        socket,
        frames
            .into_iter()
            .map(|frame| LinkFrame::Data(frame.into()))
            .collect(),
        reader,
    )
}

fn write_frames_raw(
    socket: &WebSocket,
    frames: Vec<LinkFrame>,
    reader: EgressReader,
) -> worker::Result<()> {
    for frame in frames {
        let text = encode_central_egress(&frame, reader)
            .map_err(|error| worker::Error::RustError(error.to_string()))?;
        write_central_text(socket, text)?;
    }
    Ok(())
}
