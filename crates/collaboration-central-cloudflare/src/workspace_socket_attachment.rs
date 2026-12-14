//! Authority and service registration kept with the physical hibernating socket.

use central_link_protocol::{SocketDirectMailOffers, SocketMacCallState};
use collaboration_central_core::ticket_authority_feed::{
    PersistedTicketFeedCursor, TicketAuthorityScope,
};
use fleet_contracts::MachineConnectionAttachment;
use serde::{Deserialize, Serialize};
use worker::{Result, State, WebSocket};
use workspace_ids::{MachineId, PersonId, RouterRunId};

pub(super) const SOCKET_TAG_PREFIX: &str = "typed-link:";

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct SocketAttachment {
    pub(super) authority: MachineConnectionAttachment,
    pub(super) registered_run: Option<RouterRunId>,
    /// The announcement and bounded delivery ledger belong to this physical
    /// socket across hibernation. A reconnect inherits neither.
    #[serde(default)]
    pub(super) mac_calls: SocketMacCallState,
    #[serde(default)]
    pub(super) mail_offers: SocketDirectMailOffers,
    /// An open marker without cursors requires a new sync.
    #[serde(default)]
    pub(super) ticket_feed_open: bool,
    #[serde(default)]
    pub(super) ticket_feeds: Vec<PersistedTicketFeedCursor>,
}

// A Router resyncs on a new physical link. A daemon can follow several machines.
pub(super) const MAX_MACHINE_SESSIONS_PER_SOCKET: usize = 1;
pub(super) const MAX_PERSON_SESSIONS_PER_SOCKET: usize = 16;

#[derive(Debug, Eq, PartialEq)]
pub(super) enum SocketTicketFeedState {
    None,
    LegacyUnpersisted,
    Persisted(Vec<PersistedTicketFeedCursor>),
    Invalid,
}

impl SocketTicketFeedState {
    fn classify(
        marked: bool,
        feeds: Vec<PersistedTicketFeedCursor>,
        limit: usize,
        owns: impl Fn(&TicketAuthorityScope) -> bool,
    ) -> Self {
        if feeds.is_empty() {
            return if marked {
                Self::LegacyUnpersisted
            } else {
                Self::None
            };
        }
        let mut seen = std::collections::BTreeSet::new();
        if !marked
            || feeds.len() > limit
            || feeds
                .iter()
                .any(|feed| !owns(&feed.scope) || !seen.insert(&feed.sync_id))
        {
            return Self::Invalid;
        }
        Self::Persisted(feeds)
    }

    pub(super) fn for_machine(record: SocketAttachment) -> Self {
        Self::classify(
            record.ticket_feed_open,
            record.ticket_feeds,
            MAX_MACHINE_SESSIONS_PER_SOCKET,
            |scope| matches!(scope, TicketAuthorityScope::Machine { machine } if machine == record.authority.machine_id()),
        )
    }

    pub(super) fn for_person(
        owner: &PersonId,
        marked: bool,
        feeds: Vec<PersistedTicketFeedCursor>,
    ) -> Self {
        Self::classify(
            marked,
            feeds,
            MAX_PERSON_SESSIONS_PER_SOCKET,
            |scope| matches!(scope, TicketAuthorityScope::PersonOnMachine { person, .. } if person == owner),
        )
    }
}

impl SocketAttachment {
    pub(super) fn new(authority: MachineConnectionAttachment) -> Self {
        Self {
            authority,
            registered_run: None,
            mac_calls: SocketMacCallState::default(),
            mail_offers: SocketDirectMailOffers::default(),
            ticket_feed_open: false,
            ticket_feeds: Vec::new(),
        }
    }

    pub(super) fn save_ticket_feeds(
        socket: &WebSocket,
        feeds: Vec<PersistedTicketFeedCursor>,
    ) -> Result<()> {
        let mut attachment = Self::read(socket)?
            .ok_or_else(|| worker::Error::RustError("connection identity missing".to_owned()))?;
        attachment.ticket_feed_open = !feeds.is_empty();
        attachment.ticket_feeds = feeds;
        attachment.save(socket)
    }

    pub(super) fn read(socket: &WebSocket) -> Result<Option<Self>> {
        socket.deserialize_attachment()
    }

    pub(super) fn save(&self, socket: &WebSocket) -> Result<()> {
        socket.serialize_attachment(self)
    }
}

pub(super) fn is_current_socket(state: &State, socket: &WebSocket, machine: &MachineId) -> bool {
    let Some(physical_tag) = socket_tag(state, socket) else {
        return false;
    };
    let mut open = state
        .get_websockets_with_tag(machine.as_str())
        .into_iter()
        .filter(socket_open);
    let Some(current) = open.next() else {
        return false;
    };
    open.next().is_none() && socket_tag(state, &current).is_some_and(|tag| tag == physical_tag)
}

pub(super) fn socket_tag(state: &State, socket: &WebSocket) -> Option<String> {
    state
        .as_raw()
        .get_tags(socket.as_ref())
        .ok()?
        .into_iter()
        .find(|tag| tag.starts_with(SOCKET_TAG_PREFIX))
}

pub(super) fn socket_open(socket: &WebSocket) -> bool {
    socket.as_ref().ready_state() == web_sys::WebSocket::OPEN
}
