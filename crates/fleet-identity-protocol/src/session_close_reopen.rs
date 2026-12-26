//! Machine-link requests for a reversible close. Person authority never crosses this link.
use crate::{
    AttachmentGeneration, EndedSessionsPageLimit, PresentedSessionSecret, SessionSettlement,
    SessionTime,
};
use workspace_ids::{CentralSessionId, SessionId, SessionRef};
named_wire_record! {
    pub enum SessionCloseCaller as "SessionCloseCaller"
    [tag = "kind", rename_all_fields = "camelCase", rename_all = "camelCase", deny_unknown_fields] {
        RouterOperator {},
        Session { session_id: CentralSessionId, presented: PresentedSessionSecret },
    }
}

named_wire_record! {
    pub enum CloseSessionTarget as "CloseSessionTarget"
    [tag = "kind", rename_all_fields = "camelCase", rename_all = "camelCase", deny_unknown_fields] {
        CentralId { session_id: CentralSessionId, attachment_generation: AttachmentGeneration },
    }
}

named_wire_record! {
    pub struct CloseFleetSession as "CloseFleetSession"
    [rename_all = "camelCase", deny_unknown_fields] {
        pub target: CloseSessionTarget,
        pub caller: SessionCloseCaller,
    }
}

named_wire_record! {
    pub enum CloseFleetSessionReply as "CloseFleetSessionReply"
    [tag = "result", rename_all_fields = "camelCase", rename_all = "camelCase", deny_unknown_fields] {
        Closed { central_session_id: CentralSessionId, address: SessionRef, closed_at: SessionTime },
        AlreadyClosed { central_session_id: CentralSessionId, address: SessionRef, closed_at: SessionTime },
        AlreadyEnded { central_session_id: CentralSessionId, address: SessionRef, settlement: SessionSettlement },
        NoSuchSession {},
        NotAuthorized {},
    }
}

impl CloseFleetSessionReply {
    pub fn target(&self) -> Option<(&CentralSessionId, &SessionRef)> {
        match self {
            Self::Closed {
                central_session_id,
                address,
                ..
            }
            | Self::AlreadyClosed {
                central_session_id,
                address,
                ..
            }
            | Self::AlreadyEnded {
                central_session_id,
                address,
                ..
            } => Some((central_session_id, address)),
            Self::NoSuchSession {} | Self::NotAuthorized {} => None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct CloseReplyContext(CentralSessionId);
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CloseSessionOutcome(CloseFleetSessionReply);

impl CloseReplyContext {
    pub fn from_request(request: &CloseFleetSession) -> Self {
        let CloseSessionTarget::CentralId { session_id, .. } = &request.target;
        Self(session_id.clone())
    }
    pub fn check(
        self,
        reply: CloseFleetSessionReply,
    ) -> Result<CloseSessionOutcome, crate::SessionReplyMismatch> {
        if reply.target().is_some_and(|(id, _)| id != &self.0) {
            return Err(crate::SessionReplyMismatch::ControlOtherSession);
        }
        Ok(CloseSessionOutcome(reply))
    }
}

impl CloseSessionOutcome {
    pub fn into_wire(self) -> CloseFleetSessionReply {
        self.0
    }
}

named_wire_record! {
    pub enum ReopenSessionTarget as "ReopenSessionTarget"
    [tag = "kind", rename_all_fields = "camelCase", rename_all = "camelCase", deny_unknown_fields] {
        CentralId { session_id: CentralSessionId, attachment_generation: AttachmentGeneration },
    }
}

named_wire_record! {
    pub struct ReopenFleetSession as "ReopenFleetSession"
    [rename_all = "camelCase", deny_unknown_fields] {
        pub target: ReopenSessionTarget,
        pub caller: SessionCloseCaller,
    }
}

named_wire_record! {
    pub enum ReopenFleetSessionReply as "ReopenFleetSessionReply"
    [tag = "result", rename_all_fields = "camelCase", rename_all = "camelCase", deny_unknown_fields] {
        Reopened { central_session_id: CentralSessionId, address: SessionRef },
        AlreadyOpen { central_session_id: CentralSessionId, address: SessionRef },
        SessionEnded { central_session_id: CentralSessionId, address: SessionRef, settlement: SessionSettlement },
        NoSuchSession {},
        NotAuthorized {},
    }
}

impl ReopenFleetSessionReply {
    pub fn target(&self) -> Option<(&CentralSessionId, &SessionRef)> {
        match self {
            Self::Reopened {
                central_session_id,
                address,
                ..
            }
            | Self::AlreadyOpen {
                central_session_id,
                address,
                ..
            }
            | Self::SessionEnded {
                central_session_id,
                address,
                ..
            } => Some((central_session_id, address)),
            Self::NoSuchSession {} | Self::NotAuthorized {} => None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct ReopenReplyContext(CentralSessionId);
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReopenSessionOutcome(ReopenFleetSessionReply);

impl ReopenReplyContext {
    pub fn from_request(request: &ReopenFleetSession) -> Self {
        let ReopenSessionTarget::CentralId { session_id, .. } = &request.target;
        Self(session_id.clone())
    }
    pub fn check(
        self,
        reply: ReopenFleetSessionReply,
    ) -> Result<ReopenSessionOutcome, crate::SessionReplyMismatch> {
        if reply.target().is_some_and(|(id, _)| id != &self.0) {
            return Err(crate::SessionReplyMismatch::ControlOtherSession);
        }
        Ok(ReopenSessionOutcome(reply))
    }
}

impl ReopenSessionOutcome {
    pub fn into_wire(self) -> ReopenFleetSessionReply {
        self.0
    }
}

named_wire_record! {
    pub struct ClosedMachineSessions as "ClosedMachineSessions"
    [rename_all = "camelCase", deny_unknown_fields] {
        pub after_closed_at: Option<SessionTime>,
        pub after_session_id: Option<CentralSessionId>,
        #[serde(default)]
        pub limit: EndedSessionsPageLimit,
    }
}

named_wire_record! {
    pub struct ClosedMachineSession as "ClosedMachineSession"
    [rename_all = "camelCase", deny_unknown_fields] {
        pub central_session_id: CentralSessionId,
        pub agent_session_id: SessionId,
        pub closed_at: SessionTime,
    }
}

named_wire_record! {
    pub struct ClosedSessionsCursor as "ClosedSessionsCursor"
    [rename_all = "camelCase", deny_unknown_fields] {
        pub closed_at: SessionTime,
        pub central_session_id: CentralSessionId,
    }
}

#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, schemars::JsonSchema)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ClosedMachineSessionsPage {
    pub sessions: Vec<ClosedMachineSession>,
    /// An explicit null completes the walk. An omitted cursor is not evidence of a reopen.
    pub next: Option<ClosedSessionsCursor>,
}

impl<'de> serde::Deserialize<'de> for ClosedMachineSessionsPage {
    fn deserialize<D: serde::Deserializer<'de>>(decoder: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(
            remote = "ClosedMachineSessionsPage",
            rename_all = "camelCase",
            deny_unknown_fields
        )]
        struct PageFields {
            sessions: Vec<ClosedMachineSession>,
            #[serde(deserialize_with = "serde::Deserialize::deserialize")]
            next: Option<ClosedSessionsCursor>,
        }
        PageFields::deserialize(crate::named_wire_record::NamedMap(decoder))
    }
}
