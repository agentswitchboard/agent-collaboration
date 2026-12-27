//! Authority and service registration kept with the physical hibernating socket.

use central_link_protocol::{MacVocabulary, SocketDirectMailOffers, SocketMacCallState};
use collaboration_central_core::ticket_authority_feed::{
    MAX_MACHINE_SESSIONS_PER_SOCKET, MAX_PERSON_SESSIONS_PER_SOCKET, PersistedTicketFeedCursor,
    TicketAuthorityScope,
};
use collaboration_central_core::welcome_scan_policy::RemoteRetries;
use fleet_contracts::{MachineConnectionAttachment, mail_link::WelcomeRawCursor};
use serde::{Deserialize, Serialize};
use worker::{Result, State, WebSocket};
use workspace_ids::CentralSessionId;
use workspace_ids::{MachineId, PersonId, RouterRunId};

pub(super) const SOCKET_TAG_PREFIX: &str = "typed-link:";

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct SocketAttachment {
    pub(super) authority: MachineConnectionAttachment,
    #[serde(default, skip_serializing_if = "MacVocabulary::is_zero")]
    pub(super) mac_vocabulary: MacVocabulary,
    pub(super) registered_run: Option<RouterRunId>,
    /// The announcement and bounded delivery ledger belong to this physical
    /// socket across hibernation. A reconnect inherits neither.
    #[serde(default)]
    pub(super) mac_calls: SocketMacCallState,
    #[serde(default)]
    pub(super) mail_offers: SocketDirectMailOffers,
    #[serde(
        rename = "p",
        default,
        skip_serializing_if = "SocketPendingMailDrains::is_empty"
    )]
    pub(super) pending_mail_drains: SocketPendingMailDrains,
    /// An open marker without cursors requires a new sync.
    #[serde(default)]
    pub(super) ticket_feed_open: bool,
    #[serde(default)]
    pub(super) ticket_feeds: Vec<PersistedTicketFeedCursor>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SocketPendingMailDrains {
    #[serde(rename = "w", default, skip_serializing_if = "Option::is_none")]
    pub(super) initial_welcome: Option<WelcomeRawCursor>,
    #[serde(rename = "a", default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) deferred_direct_active: bool,
    #[serde(rename = "e", default, skip_serializing_if = "is_zero_u64")]
    pub(super) deferred_direct_epoch: u64,
    #[serde(rename = "c", default, skip_serializing_if = "Option::is_none")]
    pub(super) deferred_direct_cursor: Option<WelcomeRawCursor>,
    #[serde(rename = "m", default, skip_serializing_if = "Vec::is_empty")]
    pub(super) moved_backlogs: Vec<(CentralSessionId, Option<WelcomeRawCursor>, u64)>,
    #[serde(rename = "r", default, skip_serializing_if = "RemoteRetries::is_empty")]
    pub(super) retries: RemoteRetries,
}

#[cfg_attr(
    target_pointer_width = "64",
    expect(
        clippy::trivially_copy_pass_by_ref,
        reason = "Serde calls skip_serializing_if with a field reference"
    )
)]
fn is_zero_u64(epoch: &u64) -> bool {
    *epoch == 0
}

impl SocketPendingMailDrains {
    fn is_empty(&self) -> bool {
        !self.has_active_drains()
            && self.deferred_direct_cursor.is_none()
            && self.deferred_direct_epoch == 0
            && self.retries.is_empty()
    }

    pub(super) fn enqueue_moved_backlog(
        &mut self,
        session: &CentralSessionId,
        next: &mut Option<WelcomeRawCursor>,
    ) -> bool {
        use fleet_contracts::mail_link::MAX_PERSISTED_MOVED_BACKLOG_CURSORS;
        if next.is_none() {
            self.moved_backlogs.retain(|(key, _, _)| key != session);
        } else if let Some((_, cursor, epoch)) = self
            .moved_backlogs
            .iter_mut()
            .find(|(key, _, _)| key == session)
        {
            *cursor = next.take();
            *epoch = epoch.wrapping_add(1);
        } else if self.moved_backlogs.len() < MAX_PERSISTED_MOVED_BACKLOG_CURSORS {
            self.moved_backlogs.push((session.clone(), next.take(), 0));
        } else {
            return false;
        }
        true
    }

    pub(super) fn has_active_drains(&self) -> bool {
        self.initial_welcome.is_some()
            || self.deferred_direct_active
            || !self.moved_backlogs.is_empty()
    }
}

pub(super) fn mutate_pending_mail_drains<T>(
    socket: &WebSocket,
    offers: Option<SocketDirectMailOffers>,
    update: impl FnOnce(&mut SocketPendingMailDrains) -> T,
) -> Result<T> {
    let mut current = SocketAttachment::read(socket)?
        .ok_or_else(|| worker::Error::RustError("connection identity missing".into()))?;
    if let Some(offers) = offers {
        current.mail_offers = offers;
    }
    let output = update(&mut current.pending_mail_drains);
    current.save(socket)?;
    Ok(output)
}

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
    pub(super) fn new(
        authority: MachineConnectionAttachment,
        mac_vocabulary: MacVocabulary,
    ) -> Self {
        Self {
            authority,
            mac_vocabulary,
            registered_run: None,
            mac_calls: SocketMacCallState::default(),
            mail_offers: SocketDirectMailOffers::default(),
            pending_mail_drains: Default::default(),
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

#[cfg(test)]
#[path = "workspace_socket_attachment_test.rs"]
mod tests;
