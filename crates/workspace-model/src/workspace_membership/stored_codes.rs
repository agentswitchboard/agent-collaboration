//! Closed codes stored in migration 0028's text columns.

/// A stored column held text outside its closed code list: the row is corrupt.
#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
#[error("stored {code} {value:?} is not one of its closed values")]
pub struct UnknownStoredCode {
    pub code: &'static str,
    pub value: String,
}

/// Declare a closed code with its camelCase wire spelling (Serde, JSON Schema
/// and Specta) and its snake_case stored spelling, from one variant list.
macro_rules! stored_code {
    (
        $(#[$attribute:meta])*
        pub enum $code:ident {
            $($(#[$variant_attribute:meta])* $variant:ident => $stored:literal),+ $(,)?
        }
    ) => {
        $(#[$attribute])*
        #[derive(
            Clone, Copy, Debug, Eq, PartialEq, Hash, serde::Serialize, serde::Deserialize,
            schemars::JsonSchema,
        )]
        #[serde(rename_all = "camelCase")]
        #[cfg_attr(
            all(feature = "wire-export", not(target_arch = "wasm32")),
            derive(specta::Type)
        )]
        pub enum $code {
            $($(#[$variant_attribute])* $variant),+
        }

        impl $code {
            /// Every value, in declaration order.
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];

            /// The text this value is stored as.
            #[must_use]
            pub const fn as_stored(self) -> &'static str {
                match self {
                    $(Self::$variant => $stored),+
                }
            }

            /// Decode stored text; anything else is a corrupt row.
            pub fn from_stored(
                stored: &str,
            ) -> Result<Self, $crate::workspace_membership::UnknownStoredCode> {
                match stored {
                    $($stored => Ok(Self::$variant),)+
                    _ => Err($crate::workspace_membership::UnknownStoredCode {
                        code: stringify!($code),
                        value: stored.to_owned(),
                    }),
                }
            }
        }
    };
}
pub(crate) use stored_code;

stored_code! {
    /// Whether a membership row currently grants access.
    pub enum MembershipState {
        Active => "active",
        Removed => "removed",
    }
}

stored_code! {
    /// How the current membership incarnation began.
    pub enum MembershipAddedVia {
        /// The person created the workspace (fresh create only).
        Creator => "creator",
        /// An active Workspace Manager added the person.
        Invite => "invite",
        /// A Workspace Manager approved the person's Ask-to-Join request.
        JoinRequestApproved => "join_request_approved",
        /// An Org Owner joined with `JoinWorkspaceAsOwner`.
        OwnerSelfJoin => "owner_self_join",
    }
}

stored_code! {
    /// The person-target transition one `workspace_member_events` row records.
    pub enum MemberEventAction {
        Created => "created",
        Added => "added",
        RoleUpdated => "role_updated",
        Removed => "removed",
        Left => "left",
        OwnerSelfJoined => "owner_self_joined",
    }
}

stored_code! {
    /// Which path caused one `workspace_member_events` row.
    pub enum MemberEventOrigin {
        Creator => "creator",
        Invite => "invite",
        JoinRequestApproved => "join_request_approved",
        OwnerSelfJoin => "owner_self_join",
        SelfLeave => "self_leave",
        ManagerAction => "manager_action",
    }
}

stored_code! {
    /// The kind of one shared durable Central action approval (`initiative/D119`).
    /// The 0028 table holds every kind; each kind's reader filters on it.
    pub enum DurableActionKind {
        WorkspaceJoin => "workspace_join",
        /// Admitting a directly opened interactive chat to Central.
        SessionAdmission => "session_admission",
        /// A full-access create, or a running session's elevation into it.
        SessionFullAccess => "session_full_access",
        /// One guarded MCP tool call awaiting a human decision (switchboard-mcp-portal
        /// D11). Its requester is NULL when a Workspace Bot made the call; join and
        /// session readers refuse it as a foreign kind.
        McpToolCall => "mcp_tool_call",
    }
}

stored_code! {
    /// Who caused one governance event: a person, or Central's clock expiring a
    /// pending request inside an applying turn.
    pub enum GovernanceActorKind {
        Person => "person",
        SystemClock => "system_clock",
    }
}

stored_code! {
    /// What one governance event is about.
    pub enum GovernanceSubjectKind {
        JoinRequest => "join_request",
        OrgWorkspaceSettings => "org_workspace_settings",
        /// A `session_admission` or `session_full_access` approval.
        SessionApproval => "session_approval",
    }
}

stored_code! {
    /// The transition one `workspace_governance_events` row records.
    pub enum GovernanceEventAction {
        JoinRequested => "join_requested",
        JoinApproved => "join_approved",
        JoinDeclined => "join_declined",
        JoinWithdrawn => "join_withdrawn",
        JoinExpired => "join_expired",
        JoinSuperseded => "join_superseded",
        OrgSettingsUpdated => "org_settings_updated",
        SessionApprovalRequested => "session_approval_requested",
        SessionApprovalApproved => "session_approval_approved",
        SessionApprovalDeclined => "session_approval_declined",
        SessionApprovalWithdrawn => "session_approval_withdrawn",
        SessionApprovalExpired => "session_approval_expired",
        SessionApprovalConsumed => "session_approval_consumed",
    }
}

#[cfg(test)]
#[path = "stored_codes_test.rs"]
mod tests;
