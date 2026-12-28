//! The non-consuming check ties a refusal or answer to the proposed start.
use crate::SessionStartExecution;
use crate::{HarnessKind, PresentedSessionSecret, RegisterSessionRefusal, SessionCreateGrant};
use workspace_ids::{CentralSessionId, PersonId, WorkspaceId};

named_wire_record! {
    pub enum StartAuthority as "StartAuthority"
    [tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase", deny_unknown_fields] {
        RouterOperator {},
        Session { session_id: CentralSessionId, presented: PresentedSessionSecret },
        SessionOrdinary { session_id: CentralSessionId, presented: PresentedSessionSecret },
        SessionOrdinaryGrant { grant: SessionCreateGrant, creator: CentralSessionId },
        OwnerGrant { grant: SessionCreateGrant, person_id: PersonId },
        ParentGrant { grant: SessionCreateGrant, parent: CentralSessionId },
    }
}

named_wire_record! {
    pub struct CheckSessionStartEligibility as "CheckSessionStartEligibility"
    [rename_all = "camelCase", deny_unknown_fields] {
        pub execution: SessionStartExecution,
        pub workspace_id: WorkspaceId,
        pub agent_program: HarnessKind,
        pub authority: StartAuthority,
    }
}

impl CheckSessionStartEligibility {
    /// The response binds the complete proposal without echoing a secret.
    pub fn binding(&self) -> Result<[u8; 32], serde_json::Error> {
        use sha2::{Digest, Sha256};
        let bytes = zeroize::Zeroizing::new(serde_json::to_vec(self)?);
        Ok(Sha256::digest(bytes.as_slice()).into())
    }
}

named_wire_record! {
    pub enum SessionStartEligibility as "SessionStartEligibility"
    [tag = "result", rename_all = "camelCase", rename_all_fields = "camelCase", deny_unknown_fields] {
        Eligible { workspace_id: WorkspaceId, binding: [u8;32] },
        Refused { reason: RegisterSessionRefusal },
    }
}
