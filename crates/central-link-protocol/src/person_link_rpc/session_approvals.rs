//! Session approvals (`initiative/D119`, owner decision P1): admitting a
//! directly opened interactive chat (`session_admission`) and starting or
//! elevating a session into full access (`session_full_access`). Both are rows
//! in Central's shared durable action approval envelope. Only the enrolled
//! Mac's owner who is also an active workspace member with `UseMachines`, with
//! a fresh second factor, may decide one.

use super::PersonWorkspacePageLimit;
use super::person_wire_codec::{person_wire_record, person_wire_union};
use fleet_identity_protocol::{EnrollmentId, HarnessKind, OrganizationId};
use fleet_rpc::{IndependentReplyRpc, Rpc};
use serde::{Deserialize, Serialize};
use std::num::NonZeroU32;
use workspace_ids::{
    CentralSessionId, MachineId, PersonId, RequestId, SessionApprovalId, SessionId, WorkspaceId,
};
use workspace_model::workspace_membership::{
    JoinNote, JoinRequestOutcomeError, JoinRequestResolution, JoinRequestState,
};
use workspace_model::{ResourceName, Timestamp};

pub use super::workspace_join_requests::JoinRequestDecision;

/// The most UTF-8 bytes one full-access target label may hold.
pub const FULL_ACCESS_TARGET_TEXT_MAX_BYTES: usize = 128;

/// One endpoint, operation or mode name inside a full-access target: 1 to 128
/// UTF-8 bytes without control characters.
#[derive(Clone, Debug, Eq, PartialEq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(try_from = "String", into = "String")]
#[schemars(extend("minLength" = 1, "maxLength" = FULL_ACCESS_TARGET_TEXT_MAX_BYTES))]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub struct FullAccessTargetText(String);

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("a full-access target label must hold 1 to 128 bytes without control characters")]
pub struct InvalidFullAccessTargetText;

impl TryFrom<String> for FullAccessTargetText {
    type Error = InvalidFullAccessTargetText;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        if value.trim().is_empty()
            || value.len() > FULL_ACCESS_TARGET_TEXT_MAX_BYTES
            || value.chars().any(char::is_control)
        {
            return Err(InvalidFullAccessTargetText);
        }
        Ok(Self(value))
    }
}

impl From<FullAccessTargetText> for String {
    fn from(value: FullAccessTargetText) -> Self {
        value.0
    }
}

impl FullAccessTargetText {
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Which kind of session approval a row is.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub enum SessionApprovalKind {
    SessionAdmission,
    SessionFullAccess,
}

person_wire_union! {
    tag = "kind";
    /// Exactly what one full-access approval lets the Mac do once.
    pub enum SessionFullAccessTarget {
        /// Start a new session on one Host endpoint, for one create operation,
        /// in one full-access mode.
        CreateSession {
            endpoint_id: FullAccessTargetText,
            operation_id: FullAccessTargetText,
            mode: FullAccessTargetText,
        },
        /// Move one running registered session into one full-access mode.
        ElevateSession {
            central_session_id: CentralSessionId,
            agent_session_id: SessionId,
            mode: FullAccessTargetText,
        },
    }
}

person_wire_union! {
    tag = "kind";
    /// What one session approval would allow, by kind.
    pub enum SessionApprovalSubject {
        /// Admit the Mac's directly opened chat `agent_session_id` to Central.
        SessionAdmission {
            agent_session_id: SessionId,
            harness: HarnessKind,
        },
        /// Run the named target once in full access.
        SessionFullAccess {
            target: SessionFullAccessTarget,
            requested_by_session_id: Option<CentralSessionId> => "Option::deserialize",
            note: Option<JoinNote> => "Option::deserialize",
        },
    }
}

impl SessionApprovalSubject {
    #[must_use]
    pub const fn kind(&self) -> SessionApprovalKind {
        match self {
            Self::SessionAdmission { .. } => SessionApprovalKind::SessionAdmission,
            Self::SessionFullAccess { .. } => SessionApprovalKind::SessionFullAccess,
        }
    }
}

person_wire_record! {
    check = SessionActionApprovalRecord::check_outcome;
    /// One session approval as the Mac owner and the Mac see it.
    pub struct SessionActionApprovalRecord {
        pub approval_id: SessionApprovalId,
        pub workspace_id: WorkspaceId,
        pub workspace_name: ResourceName,
        pub machine_id: MachineId,
        pub enrollment_id: EnrollmentId,
        /// The Mac's enrolled owner, who alone may decide it.
        pub owner_person_id: PersonId,
        pub subject: SessionApprovalSubject,
        pub state: JoinRequestState,
        pub resolution_reason: Option<JoinRequestResolution> => "Option::deserialize",
        pub decided_by_person_id: Option<PersonId> => "Option::deserialize",
        pub decided_at: Option<Timestamp> => "Option::deserialize",
        /// Set once, when the Mac used the approval.
        pub consumed_at: Option<Timestamp> => "Option::deserialize",
        pub expires_at: Timestamp,
        pub created_at: Timestamp,
        pub updated_at: Timestamp,
    }
}

/// A session approval's outcome fields disagree.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum SessionApprovalOutcomeError {
    #[error(transparent)]
    Outcome(#[from] JoinRequestOutcomeError),
    #[error("only an approved session approval can have been used")]
    ConsumedWithoutApproval,
}

impl SessionActionApprovalRecord {
    /// The state, its resolution, its decider and its decision time agree, and
    /// only an approved row was used. Decoding refuses a record that fails this.
    pub fn check_outcome(&self) -> Result<(), SessionApprovalOutcomeError> {
        self.state.check_resolution(self.resolution_reason)?;
        self.state.check_decision(
            self.decided_by_person_id.is_some(),
            self.decided_at.is_some(),
        )?;
        if self.consumed_at.is_some() && self.state != JoinRequestState::Approved {
            return Err(SessionApprovalOutcomeError::ConsumedWithoutApproval);
        }
        Ok(())
    }

    #[must_use]
    pub const fn kind(&self) -> SessionApprovalKind {
        self.subject.kind()
    }
}

person_wire_record! {
    /// Where a `ListMyMachineSessionApprovals` walk continues; it must name
    /// the caller.
    pub struct SessionApprovalCursor {
        pub owner_person_id: PersonId,
        pub approval_id: SessionApprovalId,
    }
}

/// The Person link call that carries [`PersonSessionApprovalOp`].
pub struct PersonSessionApprovalRpc;

impl IndependentReplyRpc for PersonSessionApprovalRpc {}

impl Rpc for PersonSessionApprovalRpc {
    type Target = OrganizationId;
    type Request = PersonSessionApprovalOp;
    type Reply = Box<PersonSessionApprovalReply>;
}

person_wire_union! {
    tag = "operation";
    /// One call a Mac owner makes about their machines' session approvals.
    pub enum PersonSessionApprovalOp {
        /// The caller's machines' approvals, in `approvalId` order.
        ListMyMachineSessionApprovals {
            workspace_id: Option<WorkspaceId> => "Option::deserialize",
            kind: Option<SessionApprovalKind> => "Option::deserialize",
            after: Option<SessionApprovalCursor> => "Option::deserialize",
            limit: PersonWorkspacePageLimit,
        },
        /// Read one approval on a machine the caller owns.
        ReadSessionApproval { approval_id: SessionApprovalId },
        /// Approve or decline a pending approval (2FA within 900 s).
        DecideSessionApproval {
            operation_id: RequestId,
            approval_id: SessionApprovalId,
            decision: JoinRequestDecision,
        },
        /// Withdraw a pending approval on one of the caller's machines.
        WithdrawSessionApproval {
            operation_id: RequestId,
            approval_id: SessionApprovalId,
        },
    }
}

impl PersonSessionApprovalOp {
    #[must_use]
    pub const fn is_read(&self) -> bool {
        match self {
            Self::ListMyMachineSessionApprovals { .. } | Self::ReadSessionApproval { .. } => true,
            Self::DecideSessionApproval { .. } | Self::WithdrawSessionApproval { .. } => false,
        }
    }
}

person_wire_union! {
    tag = "result";
    /// The answer to one `PersonSessionApprovalOp`. A retry within 24 hours
    /// answers with the original receipt.
    pub enum PersonSessionApprovalReply {
        Page {
            approvals: Vec<SessionActionApprovalRecord>,
            next: Option<SessionApprovalCursor> => "Option::deserialize",
        },
        Approval { approval: Box<SessionActionApprovalRecord> },
        Decided { approval: Box<SessionActionApprovalRecord> },
        Withdrawn { approval_id: SessionApprovalId },
        Refused { reason: PersonSessionApprovalRefusal },
    }
}

person_wire_union! {
    tag = "kind";
    /// Why Central refused a Mac owner's session approval call.
    pub enum PersonSessionApprovalRefusal {
        NotPermitted {},
        SecondFactorRequired { within_seconds: NonZeroU32 },
        /// The caller is not the enrolled owner of the approval's machine.
        NotMachineOwner {},
        /// The caller is not an active member with `UseMachines` in the
        /// approval's workspace.
        NotMember {},
        WorkspaceArchived {},
        ApprovalNotFound {},
        ApprovalAlreadyTerminal {},
        InvalidCursor {},
        OperationConflict {},
    }
}

#[cfg(test)]
#[path = "session_approvals_test.rs"]
mod tests;
