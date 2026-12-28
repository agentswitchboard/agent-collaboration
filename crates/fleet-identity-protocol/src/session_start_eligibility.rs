//! The non-consuming check ties a refusal or answer to the proposed start.
use crate::SessionStartExecution;
use crate::{HarnessKind, PresentedSessionSecret, RegisterSessionRefusal, SessionCreateGrant};
use workspace_ids::{CentralSessionId, PersonId, WorkspaceId};

named_wire_record! {
    pub enum StartAuthority as "StartAuthority"
    [tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase", deny_unknown_fields] {
        RouterOperator {},
        Session { session_id: CentralSessionId, presented: PresentedSessionSecret },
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

/// SHA-512 commitment to a proposed start, encoded as exactly 64 octets.
#[derive(Clone, Copy, Debug, Eq, PartialEq, schemars::JsonSchema)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
#[schemars(with = "Vec<u8>", extend("minItems" = 64, "maxItems" = 64))]
pub struct SessionStartBinding([u8; 64]);

impl serde::Serialize for SessionStartBinding {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.as_slice().serialize(serializer)
    }
}

impl<'de> serde::Deserialize<'de> for SessionStartBinding {
    fn deserialize<D: serde::Deserializer<'de>>(decoder: D) -> Result<Self, D::Error> {
        let bytes = Vec::<u8>::deserialize(decoder)?;
        bytes.try_into().map(Self).map_err(|_: Vec<u8>| {
            serde::de::Error::custom("session start binding must contain exactly 64 bytes")
        })
    }
}

impl CheckSessionStartEligibility {
    /// The response binds the complete proposal without echoing a secret.
    pub fn binding(&self) -> Result<SessionStartBinding, serde_json::Error> {
        use sha2::{Digest, Sha512};
        let bytes = zeroize::Zeroizing::new(serde_json::to_vec(self)?);
        Ok(SessionStartBinding(Sha512::digest(bytes.as_slice()).into()))
    }
}

named_wire_record! {
    pub enum SessionStartEligibility as "SessionStartEligibility"
    [tag = "result", rename_all = "camelCase", rename_all_fields = "camelCase", deny_unknown_fields] {
        Eligible { workspace_id: WorkspaceId, binding: SessionStartBinding },
        Refused { reason: RegisterSessionRefusal },
    }
}
