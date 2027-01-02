//! The session lifecycle calls on the authenticated link (D57): register once
//! after the agent names the session, end by central id or by address, and
//! ask which of this machine's sessions central has ended.
//!
//! The machine and enrollment of every call come from the authenticated link,
//! never from the request.

use crate::{
    AttachmentGeneration, HarnessKind, SessionCreateGrant, SessionSecret, SessionTime, SessionTitle,
};
use serde::{Deserialize, Deserializer, de::value::StrDeserializer};
use workspace_ids::{CentralSessionId, SessionApprovalId, SessionId, SessionRef, WorkspaceId};

/// The ordered reasons a session proof may be refused.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SessionProofRefusal {
    NoSecret,
    NoSuchSession,
    SessionEnded,
    SessionClosed,
    WrongSecret,
    WorkspaceNotAllowed,
}

/// Address and standing of one Central session in the same organization transaction.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SessionStandingRecord {
    pub address: SessionRef,
    pub standing: SessionRecipientStanding,
}

/// The effective standing of a registered address for a new addressed effect.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SessionRecipientStanding {
    Missing,
    Detached { session_id: CentralSessionId },
    Ended,
    Closed { session_id: CentralSessionId },
    WorkspaceNotAllowed,
    Live { session_id: CentralSessionId },
}

#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, schemars::JsonSchema)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RegisterFleetSession {
    /// The id the agent gave its session; with the link's machine it is the
    /// session's address for ever.
    pub agent_session_id: SessionId,
    /// Required for an ordinary session; a delegate that names none (omitted
    /// or `null`) works in its parent's workspace.
    pub workspace_id: Option<WorkspaceId>,
    pub agent_program: HarnessKind,
    pub session_kind: SessionKind,
    pub creator: SessionCreator,
    pub mode: RegisterMode,
    /// The title the Router knows when it registers, stored with a new
    /// session at title sequence 0 (R57). Omitted or `null` when it knows
    /// none; a crash-recovery register leaves the stored title as it is.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<SessionTitle>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub working_folder: Option<crate::SessionWorkingFolder>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<crate::SessionSummaryText>,
}

impl<'de> Deserialize<'de> for RegisterFleetSession {
    fn deserialize<Decoder: Deserializer<'de>>(decoder: Decoder) -> Result<Self, Decoder::Error> {
        #[derive(Deserialize)]
        #[serde(
            remote = "RegisterFleetSession",
            rename_all = "camelCase",
            deny_unknown_fields
        )]
        struct RegisterFields {
            agent_session_id: SessionId,
            #[serde(default)]
            workspace_id: Option<WorkspaceId>,
            #[serde(deserialize_with = "deserialize_agent_program")]
            agent_program: HarnessKind,
            session_kind: SessionKind,
            creator: SessionCreator,
            mode: RegisterMode,
            #[serde(default)]
            title: Option<SessionTitle>,
            #[serde(default)]
            working_folder: Option<crate::SessionWorkingFolder>,
            #[serde(default)]
            summary: Option<crate::SessionSummaryText>,
        }
        RegisterFields::deserialize(crate::named_wire_record::NamedMap(decoder))
    }
}

fn deserialize_agent_program<'de, Decoder: Deserializer<'de>>(
    decoder: Decoder,
) -> Result<HarnessKind, Decoder::Error> {
    let spelling = String::deserialize(decoder)?;
    HarnessKind::deserialize(StrDeserializer::new(&spelling))
}

named_wire_record! {
    /// `Initial` is a Router's one register for a launched session.
    /// `CrashRecovery` is sent after a restart for a session still launched:
    /// central rotates the secret of a matching session whose secret has not
    /// yet been used, and otherwise answers `AlreadyRegistered` (D77, D95).
    pub enum RegisterMode as "RegisterMode"
    [tag = "kind", rename_all = "camelCase", deny_unknown_fields] {
        Initial {},
        CrashRecovery {},
        Ephemeral { recovery: bool },
    }
}

named_wire_record! {
    pub enum SessionCreator as "SessionCreator"
    [tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase", deny_unknown_fields] {
        Session {
            session_id: CentralSessionId,
            presented: PresentedSessionSecret,
        },
        RouterOperator {},
        CentralGrant {
            grant: SessionCreateGrant,
            execution: crate::SessionStartExecution,
        },
        /// A directly opened interactive chat its Mac's owner approved
        /// (`session_admission`, D119). An initial registration uses the
        /// approval once, in the registration's own transaction; a
        /// crash-recovery registration (D95) of the session it created may
        /// name it again to rotate a never-confirmed secret.
        SessionAdmissionApproval {
            approval_id: SessionApprovalId,
        },
    }
}

named_wire_record! {
    pub enum PresentedSessionSecret as "PresentedSessionSecret"
    [tag = "kind", rename_all = "camelCase", deny_unknown_fields] {
        Secret { secret: SessionSecret },
        Nothing {},
    }
}

named_wire_record! {
    pub enum SessionKind as "SessionKind"
    [tag = "kind", rename_all = "camelCase", deny_unknown_fields] {
        Ordinary {},
        Delegate { parent: CentralSessionId },
    }
}

named_wire_record! {
    /// The creator answers come first, in the order of R5, before anything
    /// about the new session is read.
    pub enum RegisterFleetSessionReply as "RegisterFleetSessionReply"
    [tag = "result", rename_all = "camelCase", rename_all_fields = "camelCase", deny_unknown_fields] {
        Registered {
            central_session_id: CentralSessionId,
            address: SessionRef,
            secret: SessionSecret,
        },
        /// The address already names a live session, and this register
        /// changed nothing.
        AlreadyRegistered {},
        /// The address names a session that has ended (also by its
        /// enrollment's end); it is never registered again, and this register
        /// changed nothing (R2, R46).
        AddressEnded {},
        Refused { reason: RegisterSessionRefusal },
        NoSecret {},
        NoSuchSession {},
        SessionEnded {},
        WrongSecret {},
    }
}

named_wire_record! {
    pub enum RegisterSessionRefusal as "RegisterSessionRefusal"
    [tag = "kind", rename_all = "camelCase", deny_unknown_fields] {
        /// An ordinary session names no workspace.
        WorkspaceRequired {},
        WorkspaceNotFound {},
        WorkspaceNotActive {},
        /// The machine may not use the workspace.
        WorkspaceNotAllowed {},
        CrossWorkspaceDelegateDenied {},
        MachineOwnerNotMember {},
        CreatorNotAllowed {},
        ParentNotValid {},
        /// The admission approval is missing, not approved, already used,
        /// expired, or for another machine, enrollment, chat, workspace or
        /// harness. Nothing was registered.
        AdmissionApprovalNotUsable {},
    }
}

named_wire_record! {
    pub struct EndFleetSession as "EndFleetSession"
    [rename_all = "camelCase", deny_unknown_fields] {
        pub target: EndSessionTarget,
        pub cause: RouterEndCause,
    }
}

named_wire_record! {
    /// An address is the link's machine with the agent's session id.
    /// `CentralId` carries the observed `attachment_generation` so a retained
    /// end from an earlier attachment cannot settle a later attachment, even
    /// after returning to the same machine and harness address (A -> B -> A).
    pub enum EndSessionTarget as "EndSessionTarget"
    [tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase", deny_unknown_fields] {
        CentralId {
            session_id: CentralSessionId,
            attachment_generation: AttachmentGeneration,
        },
        Address { agent_session_id: SessionId },
    }
}

named_wire_record! {
    pub enum RouterEndCause as "RouterEndCause"
    [tag = "kind", rename_all = "camelCase", deny_unknown_fields] {
        EndedForGood {},
        GivenUp {},
    }
}

named_wire_record! {
    pub enum EndFleetSessionReply as "EndFleetSessionReply"
    [tag = "result", rename_all = "camelCase", rename_all_fields = "camelCase", deny_unknown_fields] {
        /// This end settled the session.
        Settled {
            central_session_id: CentralSessionId,
            address: SessionRef,
            settlement: SessionSettlement,
        },
        AlreadySettled {
            central_session_id: CentralSessionId,
            address: SessionRef,
            settlement: SessionSettlement,
        },
        /// Central never registered the target; nothing was written (D103 B).
        NoSuchSession {},
    }
}

named_wire_record! {
    pub enum SessionSettlement as "SessionSettlement"
    [tag = "state", rename_all = "camelCase", deny_unknown_fields] {
        Ended {
            cause: EndedSessionCause,
            time: SessionTime,
        },
    }
}

named_wire_record! {
    pub enum EndedSessionCause as "EndedSessionCause"
    [tag = "kind", rename_all = "camelCase", deny_unknown_fields] {
        EndedForGood {},
        GivenUp {},
        Revoked {},
        MachineRevoked {},
    }
}

impl From<RouterEndCause> for EndedSessionCause {
    fn from(cause: RouterEndCause) -> Self {
        match cause {
            RouterEndCause::EndedForGood {} => Self::EndedForGood {},
            RouterEndCause::GivenUp {} => Self::GivenUp {},
        }
    }
}

named_wire_record! {
    pub struct PromoteEphemeralSession as "PromoteEphemeralSession"
    [rename_all = "camelCase", deny_unknown_fields] {
        pub session_id: CentralSessionId,
        pub agent_session_id: SessionId,
        pub attachment_generation: AttachmentGeneration,
    }
}
named_wire_record! {
    pub enum PromoteEphemeralSessionReply as "PromoteEphemeralSessionReply"
    [tag = "result", rename_all = "camelCase", deny_unknown_fields] {
        Promoted {},
        AlreadyPromoted {},
        NotFound {},
        NotPermitted {},
    }
}
