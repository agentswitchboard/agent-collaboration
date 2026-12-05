//! Owner-authorized Central session reattachment contracts (D111 Option A).
//!
//! An Organization Owner authorizes one scoped, single-use reattachment over
//! the signed person link (`AuthorizeSessionReattachment`), receiving a
//! non-secret `authorization_id`. The target machine claims that authorization
//! over its authenticated machine link (`ReattachSession`), advancing
//! `attachment_generation`, replacing the session's secret hash, and receiving
//! the fresh replacement `SessionSecret` only after commit.

use crate::{
    AttachmentGeneration, EnrollmentId, ReattachmentAuthorizationId, SessionSecret, UnixMillis,
};
use std::num::NonZeroU32;
use workspace_ids::{CentralSessionId, MachineId, RequestId, SessionId, SessionRef};

named_wire_record! {
    /// Person-link request from an Organization Owner to authorize moving a
    /// non-terminal Central session to a specific target machine, enrollment,
    /// and harness session address at an exact expected attachment generation.
    pub struct AuthorizeSessionReattachment as "AuthorizeSessionReattachment"
    [rename_all = "camelCase", deny_unknown_fields] {
        pub operation_id: RequestId,
        pub central_session_id: CentralSessionId,
        pub target_machine_id: MachineId,
        pub target_enrollment_id: EnrollmentId,
        pub target_agent_session_id: SessionId,
        pub expected_attachment_generation: AttachmentGeneration,
    }
}

named_wire_record! {
    /// Non-secret authorization handle and the exact binding it authorizes.
    pub enum AuthorizeSessionReattachmentReply as "AuthorizeSessionReattachmentReply"
    [tag = "result", rename_all = "camelCase", rename_all_fields = "camelCase", deny_unknown_fields] {
        Authorized {
            authorization_id: ReattachmentAuthorizationId,
            central_session_id: CentralSessionId,
            target_machine_id: MachineId,
            target_enrollment_id: EnrollmentId,
            target_agent_session_id: SessionId,
            expected_attachment_generation: AttachmentGeneration,
            valid_until_millis: UnixMillis,
        },
        Refused {
            reason: AuthorizeSessionReattachmentRefusal,
        },
    }
}

named_wire_record! {
    pub enum AuthorizeSessionReattachmentRefusal as "AuthorizeSessionReattachmentRefusal"
    [tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase", deny_unknown_fields] {
        NotPermitted {},
        SecondFactorRequired {
            within_seconds: NonZeroU32,
        },
        SessionNotFound {},
        SessionEnded {},
        StaleAttachmentGeneration {
            current_generation: AttachmentGeneration,
        },
        TargetMachineNotFound {},
        TargetEnrollmentNotActive {},
        WorkspaceNotAllowed {},
        AddressAlreadyClaimed {},
        OperationIdReused {},
    }
}

named_wire_record! {
    /// Machine-link request from the authorized target machine to claim a
    /// pending reattachment authorization and receive a fresh replacement
    /// Central `SessionSecret`.
    pub struct ReattachSession as "ReattachSession"
    [rename_all = "camelCase", deny_unknown_fields] {
        pub authorization_id: ReattachmentAuthorizationId,
        pub target_agent_session_id: SessionId,
    }
}

named_wire_record! {
    pub enum ReattachSessionReply as "ReattachSessionReply"
    [tag = "result", rename_all = "camelCase", rename_all_fields = "camelCase", deny_unknown_fields] {
        Reattached {
            central_session_id: CentralSessionId,
            address: SessionRef,
            enrollment_id: EnrollmentId,
            attachment_generation: AttachmentGeneration,
            secret: SessionSecret,
        },
        Refused {
            reason: ReattachSessionRefusal,
        },
    }
}

named_wire_record! {
    pub enum ReattachSessionRefusal as "ReattachSessionRefusal"
    [tag = "kind", rename_all = "camelCase", deny_unknown_fields] {
        AuthorizationNotFound {},
        AuthorizationExpired {},
        AuthorizationAlreadyUsed {},
        TargetMismatch {},
        OwnerStandingChanged {},
        SessionEnded {},
        StaleAttachmentGeneration {},
        WorkspaceNotAllowed {},
        AddressAlreadyClaimed {},
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ReattachReplyMismatch {
    #[error("the reattachment reply names a different agent session than the request")]
    AgentSessionMismatch,
    #[error("the reattachment authorization reply disagrees with the requested binding")]
    AuthorizationBindingMismatch,
    #[error("a reattached session must advance beyond generation 1")]
    GenerationNotAdvanced,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckedAuthorizeReattachmentReply(AuthorizeSessionReattachmentReply);

impl CheckedAuthorizeReattachmentReply {
    #[must_use]
    pub fn into_wire(self) -> AuthorizeSessionReattachmentReply {
        self.0
    }
}

#[derive(Debug, Clone)]
pub struct AuthorizeReattachmentReplyContext {
    central_session_id: CentralSessionId,
    target_machine_id: MachineId,
    target_enrollment_id: EnrollmentId,
    target_agent_session_id: SessionId,
    expected_attachment_generation: AttachmentGeneration,
}

impl AuthorizeReattachmentReplyContext {
    #[must_use]
    pub fn from_request(request: &AuthorizeSessionReattachment) -> Self {
        Self {
            central_session_id: request.central_session_id.clone(),
            target_machine_id: request.target_machine_id.clone(),
            target_enrollment_id: request.target_enrollment_id.clone(),
            target_agent_session_id: request.target_agent_session_id.clone(),
            expected_attachment_generation: request.expected_attachment_generation,
        }
    }

    pub fn check(
        self,
        reply: AuthorizeSessionReattachmentReply,
    ) -> Result<CheckedAuthorizeReattachmentReply, ReattachReplyMismatch> {
        match &reply {
            AuthorizeSessionReattachmentReply::Authorized {
                central_session_id,
                target_machine_id,
                target_enrollment_id,
                target_agent_session_id,
                expected_attachment_generation,
                ..
            } if *central_session_id != self.central_session_id
                || *target_machine_id != self.target_machine_id
                || *target_enrollment_id != self.target_enrollment_id
                || *target_agent_session_id != self.target_agent_session_id
                || *expected_attachment_generation != self.expected_attachment_generation =>
            {
                Err(ReattachReplyMismatch::AuthorizationBindingMismatch)
            }
            AuthorizeSessionReattachmentReply::Authorized { .. }
            | AuthorizeSessionReattachmentReply::Refused { .. } => {
                Ok(CheckedAuthorizeReattachmentReply(reply))
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckedReattachReply(ReattachSessionReply);

impl CheckedReattachReply {
    #[must_use]
    pub fn into_wire(self) -> ReattachSessionReply {
        self.0
    }
}

#[derive(Debug, Clone)]
pub struct ReattachReplyContext {
    target_agent_session_id: SessionId,
}

impl ReattachReplyContext {
    #[must_use]
    pub fn from_request(request: &ReattachSession) -> Self {
        Self {
            target_agent_session_id: request.target_agent_session_id.clone(),
        }
    }

    pub fn check(
        self,
        reply: ReattachSessionReply,
    ) -> Result<CheckedReattachReply, ReattachReplyMismatch> {
        match &reply {
            ReattachSessionReply::Reattached {
                address,
                attachment_generation,
                ..
            } => {
                if address.session_id != self.target_agent_session_id {
                    return Err(ReattachReplyMismatch::AgentSessionMismatch);
                }
                if *attachment_generation <= AttachmentGeneration::INITIAL {
                    return Err(ReattachReplyMismatch::GenerationNotAdvanced);
                }
                Ok(CheckedReattachReply(reply))
            }
            ReattachSessionReply::Refused { .. } => Ok(CheckedReattachReply(reply)),
        }
    }
}
