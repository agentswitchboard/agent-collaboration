//! Account choices, switch progress and terminal replies for version three.

use crate::object_reader::{wire_enum, wire_object, wire_string_enum};

wire_string_enum! {
    #[derive(Copy)]
    pub enum SessionAccountRoutingMode { AntigravityIsolated, ProxyV1Affinity, SingleAccountDirect }
}

wire_object! {
    pub struct SessionAccountOptions {
        pub routing_mode: SessionAccountRoutingMode,
        pub current_profile_id: Option<String>,
        pub current_label: Option<String>,
        pub turn_active: bool,
        pub turn_stalled_on_quota: bool,
        pub switch_state: SessionAccountSwitchState,
        pub accounts: Vec<SessionAccountOption>,
        pub can_switch_in_place: bool,
        pub requires_single_chat_move: bool,
        pub supported_timings: Vec<AccountSwitchTiming>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub unavailable_reason: Option<AccountSwitchRefusalCode>,
    }
}

wire_object! {
    pub struct SessionAccountOption {
        pub profile_id: String,
        pub label: String,
        pub is_current: bool,
        pub eligibility: AccountEligibility,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub quota_summary: Option<SessionAccountQuotaSummary>,
    }
}

wire_enum! {
    pub enum AccountEligibility {
        Eligible,
        FloorProtected,
        Exhausted { #[serde(default, skip_serializing_if = "Option::is_none")] reset_at_ms: Option<i64> },
        Cooldown { #[serde(default, skip_serializing_if = "Option::is_none")] until_ms: Option<i64> },
        Disabled,
        AuthRequired,
    }
}

wire_object! {
    pub struct SessionAccountQuotaSummary {
        #[serde(default, skip_serializing_if = "Option::is_none")] pub remaining_basis_points: Option<u16>,
        #[serde(default, skip_serializing_if = "Option::is_none")] pub floor_basis_points: Option<u16>,
        #[serde(default, skip_serializing_if = "Option::is_none")] pub window_label: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")] pub reset_at_ms: Option<i64>,
        #[serde(default, skip_serializing_if = "Option::is_none")] pub observed_at_ms: Option<i64>,
        pub stale: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")] pub model_family: Option<AccountModelFamily>,
    }
}

wire_string_enum! {
    #[derive(Copy)]
    pub enum AccountModelFamily { Gemini, ThirdParty, Claude, OpenAi }
}

wire_string_enum! {
    #[derive(Copy)]
    pub enum AccountSwitchPhase {
        PendingAtTurnEnd,
        RebindingAffinity,
        QuiescingSource,
        PreflightCollisionCheck,
        BackingUp,
        Moving,
        PinUpdating,
        OpeningTarget,
        QuiescingTargetForRollback,
        RollingBack,
        RollbackPending,
    }
}

wire_enum! {
    pub enum SessionAccountSwitchState {
        Idle,
        Switching { switch_id: String, target_profile_id: String, phase: AccountSwitchPhase },
        RollbackPending { switch_id: String, request_id: String, from_profile_id: String, to_profile_id: String, timing: AccountSwitchTiming, reason: String },
    }
}

wire_string_enum! {
    #[derive(Copy)]
    pub enum AccountSwitchTiming { AtTurnEnd, CancelActiveTurnAndContinue }
}

wire_enum! {
    pub enum AccountSwitchWarning {
        BelowWeeklyFloor { remaining_basis_points: Option<u16>, floor_basis_points: u16 },
        QuotaExhausted { reset_at_ms: Option<i64> },
        AccountInCooldown { until_ms: Option<i64> },
        QuotaReadingStale,
    }
}

wire_enum! {
    pub enum SessionAccountSwitchOutcome {
        Switched { switch_id: String, from_profile_id: Option<String>, to_profile_id: String, to_label: String, warnings: Vec<AccountSwitchWarning> },
        Accepted { switch_id: String, phase: AccountSwitchPhase, warnings: Vec<AccountSwitchWarning> },
        WaitingForLock { switch_id: String, reason: String },
        RolledBack { switch_id: String, restored_profile_id: String, reason: String },
        RollbackPending { switch_id: String, reason: String },
        Refused { code: AccountSwitchRefusalCode },
    }
}

wire_string_enum! {
    #[derive(Copy)]
    pub enum AccountSwitchRefusalCode {
        AlreadyOnProfile, ProfileNotEligible, ProfileNotFound, SwitchAlreadyInProgress,
        RequestIdConflict, TurnStalledUseCancelAndContinue, SupersededByNewSwitch, InterruptedByRestart,
        TargetCollision, UnknownChatArtifact, UnsupportedMediaCasFiles, UnsafeProfilePath,
        BackupFailed, DatabaseCorrupt, AffinityRebindFailed, PinConflict,
        RollbackPending, SingleAccountHarnessUntilProxyV2, TargetRequiredUntilProxyV2,
        UnsupportedHarness, PermissionDenied,
    }
}

wire_object! {
    pub struct AccountStateChangedPayload {
        pub current_profile_id: Option<String>,
        pub current_label: Option<String>,
        pub switch_state: SessionAccountSwitchState,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub terminal_outcome: Option<SessionAccountSwitchOutcome>,
    }
}
