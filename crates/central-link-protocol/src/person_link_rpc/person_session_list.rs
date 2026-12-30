//! A signed-in person lists the sessions they may read (`sessions/DEL-22`,
//! R57): sessions in workspaces where their active membership grants
//! `ReadSessions`, on machines whose allowance into that workspace is active,
//! newest registration first.
//!
//! Pages walk `(registered_at DESC, central_session_id DESC)`. Every page is
//! answered from the store as it is when it is asked, so a membership or an
//! allowance withdrawn between pages leaves nothing of it on later pages, and
//! `next` only ever names a session the page carried.

use fleet_identity_protocol::{
    AttachmentGeneration, HarnessKind, OrganizationId, SessionTime, SessionTitle,
};
use fleet_rpc::{IndependentReplyRpc, Rpc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use workspace_ids::{CentralSessionId, SessionRef, WorkspaceId};

pub const PERSON_SESSION_PAGE_LIMIT: u16 = 100;

pub struct ListPersonSessionsRpc;

impl IndependentReplyRpc for ListPersonSessionsRpc {}

impl Rpc for ListPersonSessionsRpc {
    type Target = OrganizationId;
    type Request = ListPersonSessions;
    type Reply = PersonSessionPage;
}

/// `titleContains`, `after` and `limit` may be omitted; an omitted limit is
/// 100. A title filter matches sessions whose title contains it, ASCII letters
/// compared without case; a session without a title never matches one.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ListPersonSessions {
    /// Older person clients reject unknown fields in both the page and its sessions.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub include_extended_metadata: bool,
    pub title_contains: Option<SessionTitle>,
    pub after: Option<PersonSessionCursor>,
    pub limit: PersonSessionPageLimit,
}

impl<'de> Deserialize<'de> for ListPersonSessions {
    fn deserialize<D: serde::Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Fields {
            #[serde(default)]
            include_extended_metadata: bool,
            #[serde(default)]
            title_contains: Option<SessionTitle>,
            #[serde(default)]
            after: Option<PersonSessionCursor>,
            #[serde(default)]
            limit: PersonSessionPageLimit,
        }
        let Fields {
            include_extended_metadata,
            title_contains,
            after,
            limit,
        } = approval_request_protocol::decode_named_map(input)?;
        Ok(Self {
            include_extended_metadata,
            title_contains,
            after,
            limit,
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(try_from = "u16", into = "u16")]
pub struct PersonSessionPageLimit(#[schemars(range(min = 1, max = PERSON_SESSION_PAGE_LIMIT))] u16);

impl PersonSessionPageLimit {
    #[must_use]
    pub const fn get(self) -> u16 {
        self.0
    }
}

impl Default for PersonSessionPageLimit {
    fn default() -> Self {
        Self(PERSON_SESSION_PAGE_LIMIT)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("person session page limit is outside 1..=100")]
pub struct InvalidPersonSessionPageLimit;

impl TryFrom<u16> for PersonSessionPageLimit {
    type Error = InvalidPersonSessionPageLimit;

    fn try_from(limit: u16) -> Result<Self, Self::Error> {
        (1..=PERSON_SESSION_PAGE_LIMIT)
            .contains(&limit)
            .then_some(Self(limit))
            .ok_or(InvalidPersonSessionPageLimit)
    }
}

impl From<PersonSessionPageLimit> for u16 {
    fn from(limit: PersonSessionPageLimit) -> Self {
        limit.0
    }
}

/// Where the next page starts: after this session in the walk.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PersonSessionCursor {
    pub registered_at: SessionTime,
    pub central_session_id: CentralSessionId,
}

impl<'de> Deserialize<'de> for PersonSessionCursor {
    fn deserialize<D: serde::Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Fields {
            registered_at: SessionTime,
            central_session_id: CentralSessionId,
        }
        let Fields {
            registered_at,
            central_session_id,
        } = approval_request_protocol::decode_named_map(input)?;
        Ok(Self {
            registered_at,
            central_session_id,
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PersonSessionPage {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unreadable_records: Option<u32>,
    pub sessions: Vec<PersonSessionSummary>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub next: Option<PersonSessionCursor>,
}

/// One session as a person's list shows it. `read_address` is where the
/// session is attached now and `attachment_generation` is that attachment's
/// generation, so together they name the session's current stream and tell a
/// reattached session apart from its earlier attachment at the same address;
/// `gw/DEL-08` introduces a reader to that machine. Display metadata is
/// independent of the transcript, which remains on the Mac.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PersonSessionSummary {
    pub central_session_id: CentralSessionId,
    pub read_address: SessionRef,
    pub attachment_generation: AttachmentGeneration,
    pub workspace_id: WorkspaceId,
    pub agent_program: HarnessKind,
    #[serde(deserialize_with = "Option::deserialize")]
    pub title: Option<SessionTitle>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub working_folder: Option<fleet_identity_protocol::SessionWorkingFolder>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<fleet_identity_protocol::SessionSummaryText>,
    /// A closed session can still be attached (Active) or Detached.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closed_at: Option<SessionTime>,
    pub session_state: PersonSessionState,
    pub registered_at: SessionTime,
    #[serde(deserialize_with = "Option::deserialize")]
    pub settled_at: Option<SessionTime>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum PersonSessionState {
    /// Attached to a current enrollment.
    Active,
    /// Its machine's enrollment ended; an Owner may reattach it elsewhere.
    Detached,
    /// Ended for good.
    Ended,
}

#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum PersonSessionPageBudgetError {
    /// One session encodes to more than a whole page may carry.
    #[error(
        "session {central_session_id} alone encodes to {bytes} bytes, more than a page may carry"
    )]
    SessionTooLarge {
        central_session_id: CentralSessionId,
        bytes: usize,
    },
    /// The page, or the reply frame around it, could not be encoded within
    /// its budget.
    #[error("a person session page could not be encoded within its budget")]
    Unencodable,
}

impl PersonSessionPage {
    /// The longest prefix of `fetched`, in walk order, whose encoded page fits
    /// `budget_bytes`. `more_fetched` says sessions follow `fetched`. `next`
    /// names the last session included whenever any is left for a later page,
    /// so paging always moves forward by at least one session. Central passes
    /// the bytes its whole reply frame leaves for the page.
    pub fn fill_within(
        fetched: Vec<PersonSessionSummary>,
        more_fetched: bool,
        budget_bytes: usize,
    ) -> Result<Self, PersonSessionPageBudgetError> {
        // `{"sessions":[` + `],"next":` + `}`; `next` is priced per session as
        // the cursor that session would leave, whether or not it is set.
        const PAGE_FRAME_BYTES: usize = 13 + 9 + 1;
        let mut used = PAGE_FRAME_BYTES;
        let mut sessions = Vec::with_capacity(fetched.len());
        let mut fetched = fetched.into_iter().peekable();
        while let Some(session) = fetched.peek() {
            let session_bytes = encoded_len(session)?;
            let next_bytes = encoded_len(&session.cursor())?;
            let needed = session_bytes + usize::from(!sessions.is_empty());
            if used + needed + next_bytes > budget_bytes {
                if sessions.is_empty() {
                    return Err(PersonSessionPageBudgetError::SessionTooLarge {
                        central_session_id: session.central_session_id.clone(),
                        bytes: session_bytes,
                    });
                }
                break;
            }
            used += needed;
            sessions.extend(fetched.next());
        }
        let left = fetched.peek().is_some() || more_fetched;
        let next = if left {
            sessions.last().map(PersonSessionSummary::cursor)
        } else {
            None
        };
        let page = Self {
            sessions,
            next,
            unreadable_records: None,
        };
        if encoded_len(&page)? > budget_bytes {
            return Err(PersonSessionPageBudgetError::Unencodable);
        }
        Ok(page)
    }
}

impl PersonSessionSummary {
    /// The cursor that continues the walk after this session.
    #[must_use]
    pub fn cursor(&self) -> PersonSessionCursor {
        PersonSessionCursor {
            registered_at: self.registered_at.clone(),
            central_session_id: self.central_session_id.clone(),
        }
    }
}

fn encoded_len(value: &impl Serialize) -> Result<usize, PersonSessionPageBudgetError> {
    serde_json::to_vec(value)
        .map(|encoded| encoded.len())
        .map_err(|_| PersonSessionPageBudgetError::Unencodable)
}

#[cfg(test)]
#[path = "person_session_list_test.rs"]
mod tests;
