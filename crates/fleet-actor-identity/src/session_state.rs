//! A central session's lifecycle facts under D57: registered once, reversibly
//! closed, ended for ever.
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use central_engine_model::{EngineTime, EventTag, RefusalTag, StateTag};
use fleet_identity_protocol::{
    AttachmentGeneration, EndFleetSessionReply, EndedSessionCause, EnrollmentId, HarnessKind,
    ReattachSessionReply, RegisterFleetSessionReply, RegisterMode, RouterEndCause, SessionKind,
    SessionSecret, SessionSettlement,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fmt;
use subtle::ConstantTimeEq;
use workspace_ids::{CentralSessionId, MachineId, PersonId, SessionId, SessionRef, WorkspaceId};
use zeroize::Zeroizing;

/// The one-way hash of a session's secret; central never stores the secret.
#[derive(Clone, Eq, PartialEq)]
pub struct SessionSecretHash(pub(crate) [u8; 32]);

impl SessionSecretHash {
    pub(crate) fn from_secret(secret: &SessionSecret) -> Result<Self, SessionMachineRefusal> {
        let mut bytes = Zeroizing::new([0; 32]);
        URL_SAFE_NO_PAD
            .decode_slice(secret.expose_secret(), bytes.as_mut())
            .ok()
            .filter(|written| *written == bytes.len())
            .ok_or(SessionMachineRefusal::InvalidCandidateSecret)?;
        Ok(Self(Sha256::digest(bytes.as_ref()).into()))
    }

    pub(crate) fn matches(&self, secret: &SessionSecret) -> bool {
        Self::from_secret(secret).is_ok_and(|candidate| bool::from(self.0.ct_eq(&candidate.0)))
    }

    pub(crate) fn stored(&self) -> String {
        URL_SAFE_NO_PAD.encode(self.0)
    }
}

impl fmt::Debug for SessionSecretHash {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("SessionSecretHash([REDACTED])")
    }
}

/// Whether the session has used its secret yet (D95, F9). An `Unconfirmed`
/// secret may still be rotated by a crash-recovery register; the first
/// admitted call that presents it makes it `Confirmed` in the same
/// transaction, and a confirmed secret is never replaced.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SecretBindingState {
    Unconfirmed,
    Confirmed,
}

/// Who asked for a session, as stored.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RecordedSessionCreator {
    /// The machine's Router operator.
    Operator,
    /// A live session (a delegate's parent, or an ordinary session's creator).
    Session(CentralSessionId),
    /// A signed-in member who asked Central to start the session on a machine
    /// (`workspace-collaboration/DEL-04`).
    Person(PersonId),
}

/// The facts a session is registered with. None of them ever changes.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SessionLaunch {
    pub session_id: CentralSessionId,
    pub machine_id: MachineId,
    pub enrollment_id: EnrollmentId,
    pub agent_session_id: SessionId,
    pub workspace_id: WorkspaceId,
    pub creator: RecordedSessionCreator,
    pub agent_program: HarnessKind,
    pub kind: SessionKind,
}

impl SessionLaunch {
    /// The same launch, whatever central id each was given: what a
    /// crash-recovery register must match to rotate a secret (D95).
    pub(crate) fn same_launch_as(&self, other: &Self) -> bool {
        self.machine_id == other.machine_id
            && self.enrollment_id == other.enrollment_id
            && self.agent_session_id == other.agent_session_id
            && self.workspace_id == other.workspace_id
            && self.creator == other.creator
            && self.agent_program == other.agent_program
            && self.kind == other.kind
    }

    pub fn address(&self) -> SessionRef {
        SessionRef {
            machine_id: self.machine_id.clone(),
            session_id: self.agent_session_id.clone(),
        }
    }
}

/// The mutable current physical attachment of a portable Central session.
/// Replaced atomically with a fresh secret hash and advanced generation on
/// owner-authorized reattachment (D111 Option A).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SessionAttachment {
    pub machine_id: MachineId,
    pub enrollment_id: EnrollmentId,
    pub agent_session_id: SessionId,
    pub generation: AttachmentGeneration,
}

impl SessionAttachment {
    pub fn initial_from_launch(launch: &SessionLaunch) -> Self {
        Self {
            machine_id: launch.machine_id.clone(),
            enrollment_id: launch.enrollment_id.clone(),
            agent_session_id: launch.agent_session_id.clone(),
            generation: AttachmentGeneration::INITIAL,
        }
    }

    pub fn address(&self) -> SessionRef {
        SessionRef {
            machine_id: self.machine_id.clone(),
            session_id: self.agent_session_id.clone(),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RegisteredSession {
    pub launch: SessionLaunch,
    pub attachment: SessionAttachment,
    pub secret_hash: SessionSecretHash,
    pub binding: SecretBindingState,
    pub registered_at: EngineTime,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SessionState {
    Missing,
    Active(RegisteredSession),
    Closed {
        session: RegisteredSession,
        closed_at: EngineTime,
    },
    /// The session's current enrollment ended; old attachment authority is
    /// retired, while the Central identity, durable relationships, and
    /// `attachment_generation` CAS witness remain recoverable via reattachment.
    Detached {
        session: RegisteredSession,
        detached_at: EngineTime,
        closed_at: Option<EngineTime>,
    },
    Ended {
        session: RegisteredSession,
        cause: EndedSessionCause,
        at: EngineTime,
    },
}

impl SessionState {
    pub(crate) fn closed_at(&self) -> Option<EngineTime> {
        match self {
            Self::Closed { closed_at, .. } => Some(*closed_at),
            Self::Detached { closed_at, .. } => *closed_at,
            Self::Active(_) | Self::Ended { .. } | Self::Missing => None,
        }
    }

    /// The effective state given whether the session's current enrollment has
    /// ended: enrollment loss retires old attachment authority and yields a
    /// detached, recoverable session rather than a terminal ending (D111).
    pub fn read_at(&self, enrollment_ended_at: Option<EngineTime>) -> Self {
        match (self, enrollment_ended_at) {
            (
                Self::Active(session)
                | Self::Closed { session, .. }
                | Self::Detached { session, .. },
                Some(at),
            ) => Self::Detached {
                session: session.clone(),
                detached_at: at.max(session.registered_at),
                closed_at: self.closed_at(),
            },
            _ => self.clone(),
        }
    }

    pub fn session(&self) -> Option<&RegisteredSession> {
        match self {
            Self::Missing => None,
            Self::Active(session)
            | Self::Closed { session, .. }
            | Self::Detached { session, .. }
            | Self::Ended { session, .. } => Some(session),
        }
    }
}

impl StateTag for SessionState {
    fn state_tag(&self) -> &'static str {
        match self {
            Self::Missing => "missing",
            Self::Active(_) => "active",
            Self::Closed { .. } => "closed",
            Self::Detached { .. } => "detached",
            Self::Ended { .. } => "ended",
        }
    }
    fn is_terminal(&self) -> bool {
        matches!(self, Self::Ended { .. })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SessionEvent {
    /// Every check of the creator, kind, parent and workspace passed; the
    /// launch carries a freshly minted central id the machine uses only when
    /// the address is new.
    Register {
        launch: SessionLaunch,
        mode: RegisterMode,
        /// Supplied by the service, which never persists the plaintext.
        candidate_secret: SessionSecret,
    },
    /// The first admitted call presenting the secret (F9).
    ConfirmSecret,
    Close,
    Reopen,
    /// Owner-authorized reattachment to a verified target machine/enrollment/address.
    Reattach {
        target_machine_id: MachineId,
        target_enrollment_id: EnrollmentId,
        target_agent_session_id: SessionId,
        expected_generation: AttachmentGeneration,
        candidate_secret: SessionSecret,
    },
    End {
        cause: RouterEndCause,
    },
    Revoke,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SessionApply {
    pub event: SessionEvent,
    pub enrollment_ended_at: Option<EngineTime>,
}

impl EventTag for SessionApply {
    fn event_tag(&self) -> &'static str {
        match self.event {
            SessionEvent::Register { .. } => "register",
            SessionEvent::Close => "close",
            SessionEvent::Reopen => "reopen",
            SessionEvent::ConfirmSecret => "confirm_secret",
            SessionEvent::Reattach { .. } => "reattach",
            SessionEvent::End { .. } => "end",
            SessionEvent::Revoke => "revoke",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum RevokeSessionTarget {
    CentralId { session_id: CentralSessionId },
    Address { address: SessionRef },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "result",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum RevokeSessionReply {
    Settled {
        session_id: CentralSessionId,
        machine_id: MachineId,
        settlement: SessionSettlement,
    },
    AlreadySettled {
        settlement: SessionSettlement,
    },
    NoSuchSession {},
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "state",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum RegisteredSessionState {
    Active {},
    Closed {
        at: EngineTime,
    },
    Detached {
        at: EngineTime,
    },
    Ended {
        cause: EndedSessionCause,
        at: EngineTime,
    },
}

/// A registered session as any admitted reader of the organization sees it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RegisteredSessionRecord {
    pub session_id: CentralSessionId,
    pub address: SessionRef,
    pub enrollment_id: EnrollmentId,
    pub attachment_generation: AttachmentGeneration,
    pub workspace_id: WorkspaceId,
    pub agent_program: HarnessKind,
    pub kind: SessionKind,
    pub creator: RecordedSessionCreator,
    pub state: RegisteredSessionState,
    pub registered_at: EngineTime,
}

impl RegisteredSessionRecord {
    /// Project an effective session state into a public record. A missing
    /// session has none.
    pub fn from_effective_state(state: SessionState) -> Option<Self> {
        let (session, public_state) = match state {
            SessionState::Active(session) => (session, RegisteredSessionState::Active {}),
            SessionState::Closed { session, closed_at } => {
                (session, RegisteredSessionState::Closed { at: closed_at })
            }
            SessionState::Detached {
                session,
                detached_at,
                ..
            } => (
                session,
                RegisteredSessionState::Detached { at: detached_at },
            ),
            SessionState::Ended { session, cause, at } => {
                (session, RegisteredSessionState::Ended { cause, at })
            }
            SessionState::Missing => return None,
        };
        let address = session.attachment.address();
        let enrollment_id = session.attachment.enrollment_id;
        let attachment_generation = session.attachment.generation;
        let launch = session.launch;
        Some(Self {
            session_id: launch.session_id,
            address,
            enrollment_id,
            attachment_generation,
            workspace_id: launch.workspace_id,
            agent_program: launch.agent_program,
            kind: launch.kind,
            creator: launch.creator,
            state: public_state,
            registered_at: session.registered_at,
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SessionReceipt {
    Register(RegisterFleetSessionReply),
    SecretConfirmed,
    Close(fleet_identity_protocol::CloseFleetSessionReply),
    Reopen(fleet_identity_protocol::ReopenFleetSessionReply),
    Reattach(ReattachSessionReply),
    End(EndFleetSessionReply),
    Revoke(RevokeSessionReply),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum SessionMachineRefusal {
    TimeOutOfRange,
    /// The event does not apply to the stored state.
    ContradictoryState,
    InvalidCandidateSecret,
}

impl RefusalTag for SessionMachineRefusal {
    fn refusal_tag(&self) -> &'static str {
        match self {
            Self::TimeOutOfRange => "time_out_of_range",
            Self::ContradictoryState => "contradictory_state",
            Self::InvalidCandidateSecret => "invalid_candidate_secret",
        }
    }
}
