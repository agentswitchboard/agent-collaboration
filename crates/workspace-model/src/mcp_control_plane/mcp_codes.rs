//! Closed codes stored in migration 0033's MCP control-plane columns. Each has
//! one camelCase wire spelling and one snake_case stored spelling; stored rows
//! decode through `from_stored` and fail loudly on any other text.

use crate::workspace_membership::stored_code;

stored_code! {
    /// Who may see and attach a connector (E2 `ConnectorScope`).
    pub enum ConnectorScopeKind {
        /// Registered for the whole organization.
        Org => "org",
        /// Belongs to one person; only that person sees or attaches it.
        Personal => "personal",
        /// Belongs to one workspace; no other workspace discovers it.
        WorkspacePrivate => "workspace_private",
    }
}

stored_code! {
    /// A catalog entry's lifecycle.
    pub enum ConnectorState {
        Registered => "registered",
        Disabled => "disabled",
        Removed => "removed",
    }
}

stored_code! {
    /// What kind of upstream a connector dispatches to.
    pub enum McpBackendKind {
        RemoteMcp => "remote_mcp",
        SaasApi => "saas_api",
    }
}

stored_code! {
    /// How a connector authenticates upstream.
    pub enum ConnectorAuthMode {
        NoAuth => "no_auth",
        Oauth2McpDcr => "oauth2_mcp_dcr",
        Oauth2Cimd => "oauth2_cimd",
        Oauth2PlatformApp => "oauth2_platform_app",
        Oauth2OrgByoApp => "oauth2_org_byo_app",
        ApiKey => "api_key",
    }
}

stored_code! {
    /// Whose upstream identity a connected account is (E4 `AccountOwnership`).
    pub enum AccountOwnershipKind {
        OrgShared => "org_shared",
        /// Only its owner binds it and decides its approvals (F-35).
        PersonalOwnerOnly => "personal_owner_only",
    }
}

stored_code! {
    /// The access and custody lifecycle of one account (D8).
    pub enum AccountAccessState {
        Replacing => "replacing",
        Connected => "connected",
        Disconnecting => "disconnecting",
        Disconnected => "disconnected",
    }
}

stored_code! {
    /// Token health as Vault last projected it (D8), orthogonal to access.
    pub enum AccountCredentialState {
        Active => "active",
        /// A transient upstream failure: calls answer retryable-unavailable.
        Degraded => "degraded",
        ReauthRequired => "reauth_required",
    }
}

stored_code! {
    /// How a workspace attachment binds credentials (E3).
    pub enum AttachmentBindingKind {
        NoAuth => "no_auth",
        OrgShared => "org_shared",
        PersonalOwnerOnly => "personal_owner_only",
    }
}

stored_code! {
    /// One exact-tool policy mode. `AutoDecide` is reserved for DEL-MP-4 and
    /// refused wherever a v1 rule is written.
    pub enum ToolRuleMode {
        Allow => "allow",
        Ask => "ask",
        Deny => "deny",
        AutoDecide => "auto_decide",
    }
}

stored_code! {
    /// Which subjects an attachment admits before grants narrow them.
    pub enum AttachmentSubjectPolicy {
        AllMembersAndMachines => "all_members_and_machines",
        ExplicitAllowlist => "explicit_allowlist",
        OwnerOnly => "owner_only",
    }
}

stored_code! {
    /// How an attachment's tools are exposed in tools/list.
    pub enum AttachmentLoadingMode {
        Indirect => "indirect",
        Direct => "direct",
    }
}

stored_code! {
    /// An attachment's lifecycle.
    pub enum AttachmentState {
        Enabled => "enabled",
        Paused => "paused",
        Detached => "detached",
    }
}

stored_code! {
    /// What a subject grant names.
    pub enum GrantSubjectKind {
        Machine => "machine",
        WorkspaceBot => "workspace_bot",
        Person => "person",
    }
}

stored_code! {
    /// A subject grant's ceiling: it only ever narrows.
    pub enum GrantCeilingMode {
        Inherit => "inherit",
        Ask => "ask",
        Deny => "deny",
    }
}

stored_code! {
    /// Whether a subject grant applies.
    pub enum GrantState {
        Active => "active",
        Revoked => "revoked",
    }
}

stored_code! {
    /// Whether a tool rule derives from the connector default or pins a mode.
    pub enum RuleOverrideSource {
        Inherit => "inherit",
        Explicit => "explicit",
    }
}

stored_code! {
    /// One policy proposal's lifecycle (E8).
    pub enum PolicyProposalState {
        Proposed => "proposed",
        Accepted => "accepted",
        Rejected => "rejected",
        Superseded => "superseded",
        Expired => "expired",
    }
}

stored_code! {
    /// Who caused one permission change event.
    pub enum PermissionActorKind {
        Person => "person",
        System => "system",
    }
}

stored_code! {
    /// The change one `permission_change_events` row records.
    pub enum PermissionChangeKind {
        Attach => "attach",
        Detach => "detach",
        Pause => "pause",
        Resume => "resume",
        BindAccount => "bind_account",
        CeilingUpdated => "ceiling_updated",
        OwnerDefaultUpdated => "owner_default_updated",
        RuleConfirmed => "rule_confirmed",
        GrantUpdated => "grant_updated",
        OwnerLeftAutopaused => "owner_left_autopaused",
    }
}

stored_code! {
    /// The verified kind of caller behind one MCP tool call.
    pub enum McpCallerKind {
        MachineSession => "machine_session",
        PersonOauth => "person_oauth",
        WorkspaceBot => "workspace_bot",
    }
}

stored_code! {
    /// Where an operation key came from.
    pub enum OperationKeySource {
        /// The caller's own UUIDv7 envelope `operation_key` (Router, Mac shim).
        Envelope => "envelope",
        /// Minted by Central for a stock client that sent none.
        Stock => "stock",
    }
}

stored_code! {
    /// One E6 operation's stored state.
    pub enum McpOperationStateKind {
        Ready => "ready",
        Pending => "pending",
        Armed => "armed",
        Completed => "completed",
        Ambiguous => "ambiguous",
        NotDispatched => "not_dispatched",
        ResultExpired => "result_expired",
    }
}

stored_code! {
    /// Why an armed operation ended ambiguous: it may have reached upstream.
    pub enum McpAmbiguousReason {
        VaultFetchTimeout => "vault_fetch_timeout",
        PortalDropped => "portal_dropped",
        NetworkError => "network_error",
        ArmedDeadlineElapsed => "armed_deadline_elapsed",
    }
}

stored_code! {
    /// Why a pending operation closed without ever arming.
    pub enum McpNotDispatchedReason {
        Declined => "declined",
        Withdrawn => "withdrawn",
        Expired => "expired",
        Superseded => "superseded",
    }
}

stored_code! {
    /// Who wrote one operation audit row.
    pub enum McpAuditActorKind {
        Caller => "caller",
        Person => "person",
        System => "system",
    }
}

stored_code! {
    /// One operation audit row's outcome.
    pub enum McpAuditOutcome {
        Allowed => "allowed",
        Pending => "pending",
        Approved => "approved",
        Declined => "declined",
        Denied => "denied",
        Armed => "armed",
        Completed => "completed",
        Ambiguous => "ambiguous",
        NotDispatched => "not_dispatched",
    }
}

impl ToolRuleMode {
    /// `deny > ask > auto_decide > allow`. A mandatory human decision always
    /// takes precedence, even though v1 also sends automatic decisions to a human.
    #[must_use]
    pub const fn strictness(self) -> u8 {
        match self {
            Self::Allow => 0,
            Self::AutoDecide => 1,
            Self::Ask => 2,
            Self::Deny => 3,
        }
    }

    /// The stricter of two modes.
    #[must_use]
    pub const fn strictest(self, other: Self) -> Self {
        if other.strictness() > self.strictness() {
            other
        } else {
            self
        }
    }

    /// Whether a v1 rule, ceiling or default may hold this mode.
    #[must_use]
    pub const fn is_v1(self) -> bool {
        match self {
            Self::Allow | Self::Ask | Self::Deny => true,
            Self::AutoDecide => false,
        }
    }
}

impl GrantCeilingMode {
    /// The ceiling as a mode it caps to; `Inherit` caps nothing.
    #[must_use]
    pub const fn cap(self) -> Option<ToolRuleMode> {
        match self {
            Self::Inherit => None,
            Self::Ask => Some(ToolRuleMode::Ask),
            Self::Deny => Some(ToolRuleMode::Deny),
        }
    }
}

#[cfg(test)]
#[path = "mcp_codes_test.rs"]
mod tests;
