//! The owner's pending port state, private to the reducer: what it has authorized, offered,
//! published and is waiting on at each port, between one mailbox event and the next.

use super::super::{
    InputId, LastLiveTurn, OwnerInput, OwnerSetting, RunAttempt, SessionOwnerReply,
};
use super::{
    AuthorizedWork, BatchId, DeliveryPlacement, DeliveryPlacementKind, DispatchAuthorization,
    HistoryAvailability, OwnerAddress, OwnerDeadline, PermissionModeReason, RestoreResult,
    RevokeReason, SessionObservation, SettingEvidence, TerminalWriteId,
};
use crate::session_lifecycle_machine::{CloseAttempt, LoadAttempt};
use crate::session_owner::owner_reducer::{
    OwnTurn, OwnerProjection, PendingCancelConfirmation, PreviousPromptSettlement,
};
use crate::session_setting_machine::SettingValueId;
use crate::{ProviderSettingKind, ProviderSettingsCatalog};
use session_event_model::{CapabilityReport, SessionSettings};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;
use switchboard_harness_contracts::{RestoredMode, RestoredSetting, SettingApplication};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::session_owner) enum PendingCreate {
    Opening(Uuid),
    AwaitingRegistration(Uuid),
    Adopting {
        operation: Uuid,
        wire_budget: CreateWireBudget,
    },
    Activating {
        operation: Uuid,
        wire_budget: CreateWireBudget,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::session_owner) enum CreateWireBudget {
    Original,
    AfterRegistration,
}

impl PendingCreate {
    pub const fn operation(self) -> Uuid {
        match self {
            Self::Opening(operation)
            | Self::AwaitingRegistration(operation)
            | Self::Adopting { operation, .. }
            | Self::Activating { operation, .. } => operation,
        }
    }

    pub const fn wire_deadline(self) -> Option<OwnerDeadline> {
        match self {
            Self::Opening(operation)
            | Self::Adopting {
                operation,
                wire_budget: CreateWireBudget::Original,
            }
            | Self::Activating {
                operation,
                wire_budget: CreateWireBudget::Original,
            } => Some(OwnerDeadline::Create(operation)),
            Self::Adopting {
                operation,
                wire_budget: CreateWireBudget::AfterRegistration,
            }
            | Self::Activating {
                operation,
                wire_budget: CreateWireBudget::AfterRegistration,
            } => Some(OwnerDeadline::CreateSetup(operation)),
            Self::AwaitingRegistration(_) => None,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(in crate::session_owner) enum DeliveryEvidenceState {
    Waiting,
    Offered(DeliveryPlacement),
    Recorded(DeliveryPlacementKind),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::session_owner) enum RouterAutoRequest {
    Requested,
    NotRequested,
}
impl From<bool> for RouterAutoRequest {
    fn from(requested: bool) -> Self {
        if requested {
            Self::Requested
        } else {
            Self::NotRequested
        }
    }
}
impl RouterAutoRequest {
    pub(in crate::session_owner) fn is_requested(self) -> bool {
        self == Self::Requested
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(in crate::session_owner) struct PendingPorts {
    pub address: OwnerAddress,
    pub connection_alive: bool,
    pub next_authorization: u64,
    pub authorizations: BTreeMap<DispatchAuthorization, PendingAuthorization>,
    pub admitted_inputs: BTreeSet<InputId>,
    pub selected_skills: BTreeMap<InputId, Vec<session_event_model::SelectedSkill>>,
    pub delivery_evidence: BTreeMap<InputId, DeliveryEvidenceState>,
    pub batch_sequence: u64,
    /// A new baseline supersedes reader receipts from before its stamp.
    pub latest_rebase: Option<BatchId>,
    pub retry_rebase_for: Option<BatchId>,
    pub history: HistoryAvailability,
    pub last_restore: Option<RestoreResult>,
    /// The load's history, events and typed item changes in harness order, released at
    /// activation in that order.
    pub replay: Vec<SessionObservation>,
    pub replay_completeness: Option<switchboard_harness_contracts::ReplayCompleteness>,
    pub observed: BTreeMap<ProviderSettingKind, SettingEvidence>,
    pub settings_catalogue: Option<Arc<ProviderSettingsCatalog>>,
    pub last_confirmed_catalogue: Option<Arc<ProviderSettingsCatalog>>,
    pub router_auto: RouterAutoRequest,
    pub mode_reason: Option<PermissionModeReason>,
    pub last_live_turn: Option<LastLiveTurn>,
    pub projection: OwnerProjection,
    pub restore_dependents: BTreeMap<Uuid, RunAttempt<LoadAttempt>>,
    pub create: Option<PendingCreate>,
    pub setup: Option<PreparedSetup>,
    pub route_ready: bool,
    pub latest_setting: BTreeMap<ProviderSettingKind, OwnerSetting>,
    pub queued_settings: VecDeque<QueuedSetting>,
    // The companion fast correction follows the model's ordered save.
    pub model_fast_readback: Option<(
        OwnerSetting,
        crate::FastObserved,
        Option<super::FastFollowUp>,
    )>,
    pub model_fast_after: Option<(OwnerSetting, OwnerSetting)>,
    pub restore_setting_fences:
        BTreeMap<ProviderSettingKind, (RunAttempt<LoadAttempt>, OwnerSetting)>,
    pub restore_model: Option<RestoredSetting>,
    pub restore_effort: Option<RestoredSetting>,
    pub restore_mode: Option<RestoredMode>,
    pub restore_fast_fallback: Option<SettingApplication>,
    pub restore_active_model: Option<SettingValueId>,
    pub restore_active_effort: Option<SettingValueId>,
    pub restore_notices: Vec<String>,
    pub fast_reapply: Option<OwnerSetting>,
    pub close_support: Option<(RunAttempt<CloseAttempt>, bool)>,
    pub steer_replacement: Option<OwnerInput>,
    pub unattributed_running: bool,
    pub provider_started_turn: Option<OwnerInput>,
    pub own_turn: Option<OwnTurn>,
    pub previous_wire_prompts: BTreeMap<OwnerInput, PreviousPromptSettlement>,
    pub recent_steer: Option<OwnerInput>,
    pub cancel_confirmation: Option<PendingCancelConfirmation>,
    pub unsent_prompts: BTreeMap<OwnerInput, RevokeReason>,
    pub pending_terminal: BTreeMap<TerminalWriteId, SessionOwnerReply>,
    pub terminal_sequence: u64,
}

impl PendingPorts {
    pub fn new(address: OwnerAddress) -> Self {
        Self {
            address,
            connection_alive: true,
            next_authorization: 0,
            authorizations: BTreeMap::new(),
            admitted_inputs: BTreeSet::new(),
            selected_skills: BTreeMap::new(),
            delivery_evidence: BTreeMap::new(),
            batch_sequence: 0,
            latest_rebase: None,
            retry_rebase_for: None,
            history: HistoryAvailability::Unavailable,
            last_restore: None,
            replay: Vec::new(),
            replay_completeness: None,
            observed: BTreeMap::new(),
            settings_catalogue: None,
            last_confirmed_catalogue: None,
            router_auto: RouterAutoRequest::NotRequested,
            mode_reason: None,
            last_live_turn: None,
            projection: OwnerProjection::default(),
            restore_dependents: BTreeMap::new(),
            create: None,
            setup: None,
            route_ready: false,
            latest_setting: BTreeMap::new(),
            queued_settings: VecDeque::new(),
            model_fast_readback: None,
            model_fast_after: None,
            restore_setting_fences: BTreeMap::new(),
            restore_model: None,
            restore_effort: None,
            restore_mode: None,
            restore_fast_fallback: None,
            restore_active_model: None,
            restore_active_effort: None,
            restore_notices: Vec::new(),
            fast_reapply: None,
            close_support: None,
            steer_replacement: None,
            unattributed_running: false,
            provider_started_turn: None,
            own_turn: None,
            previous_wire_prompts: BTreeMap::new(),
            recent_steer: None,
            cancel_confirmation: None,
            unsent_prompts: BTreeMap::new(),
            pending_terminal: BTreeMap::new(),
            terminal_sequence: 0,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(in crate::session_owner) struct QueuedSetting {
    pub input: InputId,
    pub setting: OwnerSetting,
    pub value: SettingValueId,
    pub expected_model: Option<SettingValueId>,
    pub context: Option<TurnSettingContext>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(in crate::session_owner) struct TurnSettingContext {
    pub reuse_confirmed: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(in crate::session_owner) struct PreparedSetup {
    pub capabilities: CapabilityReport,
    pub settings: SessionSettings,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(in crate::session_owner) enum AuthorizationStatus {
    DrainingCancel,
    Offered,
    Revoking(RevokeReason),
    Taken,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(in crate::session_owner) struct PendingAuthorization {
    pub work: AuthorizedWork,
    pub status: AuthorizationStatus,
}
