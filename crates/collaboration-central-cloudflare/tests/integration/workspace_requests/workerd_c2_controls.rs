//! External-only witness and eviction controls for the real compiled Worker.
use super::*;
use central_storage::SafeInteger;
use fleet_contracts::ClientId;

use fleet_identity_protocol::{EnrollmentId, UnixSeconds};
use std::path::PathBuf;
use workspace_ids::MachineId;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum WitnessPhase {
    Connecting,
    Baseline,
    Evicting,
    Heartbeat,
    Deciding,
    Settling,
}

#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AttachmentSnapshot {
    pub organization_id: OrganizationId,
    pub machine_id: MachineId,
    pub enrollment_id: EnrollmentId,
    pub client_id: ClientId,
    pub effective_expires_at: UnixSeconds,
}

#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WitnessRecord {
    pub sequence: u64,
    pub phase: WitnessPhase,
    pub instance_id: uuid::Uuid,
    pub event: WitnessEvent,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum EnrollmentReadQuery {
    ByEnrollment,
    MachineById,
    ActiveEnrollment,
    LinkAuthority,
}
#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum EnrollmentReadOutcome {
    Read,
    Unavailable,
}
#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum RestoreOutcome {
    Admitted,
    Refused,
    Unavailable,
}

#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum WitnessEvent {
    Constructor {
        object_id: String,
    },
    Upgrade {
        object_id: String,
        instance_id: uuid::Uuid,
        attachments: Vec<AttachmentSnapshot>,
    },
    Handler {
        object_id: String,
        instance_id: uuid::Uuid,
        attachment: AttachmentSnapshot,
    },
    EnrollmentRead {
        object_id: String,
        query: EnrollmentReadQuery,
        outcome: EnrollmentReadOutcome,
    },
    RestoreResult {
        object_id: String,
        correlation_id: central_link_protocol::CorrelationId,
        outcome: RestoreOutcome,
    },
    AlarmSnapshot {
        object_id: String,
        correlation_id: central_link_protocol::CorrelationId,
        #[serde(deserialize_with = "nullable_safe_integer")]
        earliest_due_ms: Option<SafeInteger>,
        #[serde(deserialize_with = "nullable_safe_integer")]
        alarm_ms: Option<SafeInteger>,
    },
}

fn nullable_safe_integer<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<SafeInteger>, D::Error> {
    Option::deserialize(deserializer)
}

#[derive(Debug, Deserialize, Eq, PartialEq, thiserror::Error)]
#[serde(rename_all = "camelCase")]
pub(in crate::workspace_requests) enum C2EvictionCause {
    #[error("the Durable Object still has active references")]
    ActiveReferences,
    #[error("the fixture namespace is unavailable")]
    NamespaceUnavailable,
    #[error("the fixture witness drain failed")]
    WitnessDrainFailed,
    #[error("the Workerd eviction operation failed")]
    PlatformFailure,
}

#[derive(Debug, thiserror::Error)]
pub(in crate::workspace_requests) enum C2EvictionError {
    #[error("C2 eviction failed: {0}")]
    Failed(C2EvictionCause),
    #[error("C2 eviction bridge exchange failed: {0}")]
    Bridge(#[from] StoreFailure),
    #[error("C2 eviction received an unexpected reply")]
    UnexpectedReply,
}

#[derive(Deserialize)]
#[serde(
    tag = "answer",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum BridgeReply {
    JwksRequests {
        private_gets: usize,
        unexpected_private: usize,
        public_requests: usize,
    },
    #[serde(rename = "c2Evicted")]
    C2Evicted {
        organization: OrganizationId,
    },
    #[serde(rename = "c2EvictionFailed")]
    C2EvictionFailed {
        reason: C2EvictionCause,
    },
    #[serde(rename = "c2Witness")]
    C2Witness {
        events: Vec<WitnessRecord>,
    },
    ExternalTimeSet {
        set_time_ms: SafeInteger,
    },
    CrashCutContinued {
        held: usize,
    },
    Refused {
        error: String,
    },
}

impl BridgeReply {
    fn eviction_result(self, target: &OrganizationId) -> Result<(), C2EvictionError> {
        match self {
            Self::C2Evicted { organization } if organization == *target => Ok(()),
            Self::C2EvictionFailed { reason } => Err(C2EvictionError::Failed(reason)),
            _ => Err(C2EvictionError::UnexpectedReply),
        }
    }
}

// Logs have other shapes; an answer envelope belongs to the command exchange.
pub(super) fn is_control_reply(line: &str) -> bool {
    #[derive(Deserialize)]
    struct Envelope {
        answer: String,
    }
    serde_json::from_str::<Envelope>(line).is_ok_and(|envelope| !envelope.answer.is_empty())
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub(in crate::workspace_requests) enum HeldDiagnostic {
    AlarmSnapshot,
    RestoreResult,
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub(in crate::workspace_requests) enum DiagnosticDisposition {
    Record,
    Refuse,
}

impl WorkerdHost {
    pub async fn open_c2(clock: Arc<dyn Clock>, plan: &Path) -> Result<Self, StoreFailure> {
        Self::open_configured(clock, Some(plan.to_owned()), true, true, None).await
    }
    pub async fn open_persistent_c2(
        clock: Arc<dyn Clock>,
        plan: &Path,
        persistence: PathBuf,
    ) -> Result<Self, StoreFailure> {
        Self::open_configured(clock, Some(plan.to_owned()), true, true, Some(persistence)).await
    }
    async fn c2_control(&self, request: impl Serialize) -> Result<BridgeReply, StoreFailure> {
        let bytes = serde_json::to_vec(&request).map_err(|_| StoreFailure::Unavailable)?;
        let process = self.transport.process.clone();
        let line = tokio::task::spawn_blocking(move || process.exchange(&bytes))
            .await
            .map_err(|_| StoreFailure::Unavailable)??;
        let reply = serde_json::from_str(&line).map_err(|_| StoreFailure::Unavailable)?;
        if let BridgeReply::Refused { error } = &reply {
            // The transport reports refusal without publishing arbitrary bridge text.
            let _ = error;
            return Err(StoreFailure::Unavailable);
        }
        Ok(reply)
    }
    pub(in crate::workspace_requests) async fn assert_jwks_requests(
        &self,
        expected_private_gets: usize,
    ) -> Result<(), StoreFailure> {
        let BridgeReply::JwksRequests {
            private_gets,
            unexpected_private,
            public_requests,
        } = self
            .c2_control(serde_json::json!({"jwksRequests": true}))
            .await?
        else {
            return Err(StoreFailure::Unavailable);
        };
        assert_eq!(public_requests, 0, "global outbound JWKS trap calls");
        assert_eq!(unexpected_private, 0, "non-GET or non-JWKS private calls");
        assert_eq!(
            private_gets, expected_private_gets,
            "private GET /api/auth/jwks calls"
        );
        Ok(())
    }
    pub(in crate::workspace_requests) async fn c2_evict(
        &self,
        organization: &OrganizationId,
    ) -> Result<(), C2EvictionError> {
        self.c2_control(serde_json::json!({"c2Evict":organization}))
            .await?
            .eviction_result(organization)
    }
    pub async fn c2_witness(
        &self,
        phase: WitnessPhase,
    ) -> Result<Vec<WitnessRecord>, StoreFailure> {
        match self
            .c2_control(serde_json::json!({"c2Witness":{"phase":phase}}))
            .await?
        {
            BridgeReply::C2Witness { events } => Ok(events),
            _ => Err(StoreFailure::Unavailable),
        }
    }
    pub(in crate::workspace_requests) async fn c2_hold_deciding_diagnostic(
        &self,
        kind: HeldDiagnostic,
        ordinal: usize,
        disposition: DiagnosticDisposition,
    ) -> Result<(), StoreFailure> {
        match self
            .c2_control(serde_json::json!({
                "c2Witness": {
                    "phase": WitnessPhase::Deciding,
                    "holdDecidingDiagnostic": {"kind": kind, "ordinal": ordinal, "disposition": disposition}
                }
            }))
            .await?
        {
            BridgeReply::C2Witness { .. } => Ok(()),
            _ => Err(StoreFailure::Unavailable),
        }
    }
    pub async fn c2_settle_alarms(
        &self,
        phase: WitnessPhase,
        correlation_ids: &[&central_link_protocol::CorrelationId],
    ) -> Result<Vec<WitnessRecord>, StoreFailure> {
        match self
            .c2_control(serde_json::json!({
                "c2SettleAlarms": {"phase": phase, "correlationIds": correlation_ids}
            }))
            .await?
        {
            BridgeReply::C2Witness { events } => Ok(events),
            _ => Err(StoreFailure::Unavailable),
        }
    }
    pub(in crate::workspace_requests) async fn c2_settle_refused_diagnostic(
        &self,
        refused: &central_link_protocol::CorrelationId,
        alarm_ids: &[&central_link_protocol::CorrelationId],
    ) -> Result<(), StoreFailure> {
        match self.c2_control(serde_json::json!({
            "c2SettleAlarms": {
                "phase": WitnessPhase::Deciding, "correlationIds": alarm_ids, "expectRefused": refused
            }
        })).await? {
            BridgeReply::C2Witness { .. } => Ok(()),
            _ => Err(StoreFailure::Unavailable),
        }
    }
    pub(in crate::workspace_requests) async fn c2_wait_for_upgrades(
        &self,
        phase: WitnessPhase,
        upgrades: usize,
    ) -> Result<Vec<WitnessRecord>, StoreFailure> {
        match self
            .c2_control(serde_json::json!({
                "c2Witness": {"phase": phase, "waitForUpgrades": upgrades}
            }))
            .await?
        {
            BridgeReply::C2Witness { events } => Ok(events),
            _ => Err(StoreFailure::Unavailable),
        }
    }
    /// Lets a batch held at a statement crash cut continue its commit; returns
    /// how many held batches the bridge answered.
    pub(in crate::workspace_requests) async fn continue_crash_cut(
        &self,
    ) -> Result<usize, StoreFailure> {
        match self
            .c2_control(serde_json::json!({"crashCutContinue": true}))
            .await?
        {
            BridgeReply::CrashCutContinued { held } => Ok(held),
            _ => Err(StoreFailure::Unavailable),
        }
    }
    pub async fn set_external_time_ms(&self, milliseconds: i64) -> Result<(), StoreFailure> {
        let milliseconds = SafeInteger::new(milliseconds).map_err(|_| StoreFailure::Unavailable)?;
        match self
            .c2_control(serde_json::json!({"setExternalTimeMs":milliseconds}))
            .await?
        {
            BridgeReply::ExternalTimeSet { set_time_ms } if set_time_ms == milliseconds => Ok(()),
            _ => Err(StoreFailure::Unavailable),
        }
    }
}

pub(super) async fn open_fixture(
    clock: Arc<dyn Clock>,
    persistence: Option<std::path::PathBuf>,
    capture_logs: bool,
) -> Result<WorkerdHost, StoreFailure> {
    let keys = signed::SignInKeys::start()
        .await
        .map_err(|_| StoreFailure::Unavailable)?;
    let root = tempfile::tempdir().map_err(|_| StoreFailure::Unavailable)?;
    let plan = root.path().join("signin-plan.json");
    std::fs::write(&plan, serde_json::to_vec(&serde_json::json!({"textBindings":{
            "CENTRAL_SIGN_IN_ISSUER":signed::ISSUER,"CENTRAL_SIGN_IN_AUDIENCE":signed::AUDIENCE,
            "CENTRAL_MACHINE_AUDIENCE":signed::MACHINE_AUDIENCE,
            "CENTRAL_ADMIN_AUDIENCE":signed::ADMIN_AUDIENCE,"CENTRAL_PUBLIC_ORIGIN":signed::PUBLIC_ORIGIN,
            "CENTRAL_WEB_LINK_AUDIENCE":signed::WEB_LINK_AUDIENCE,"CENTRAL_CLI_LINK_AUDIENCE":signed::CLI_LINK_AUDIENCE,
            "CENTRAL_ALLOWED_WEB_ORIGIN":signed::ALLOWED_WEB_ORIGIN,
            "CENTRAL_SIGN_IN_SERVICE_ID":"019f0000-0000-7000-8000-00000000d290"
        },"jwksFixtureUrl":keys.url})).map_err(|_| StoreFailure::Unavailable)?).map_err(|_| StoreFailure::Unavailable)?;
    // The default fixture reads no Worker logs: the bridge inherits stderr, so
    // the lifecycle tests' stderr-EOF barrier still means the bridge exited.
    let mut host =
        WorkerdHost::open_configured(clock, Some(plan), false, capture_logs, persistence).await?;
    host._fixture_keys = Some(keys);
    host._fixture_plan = Some(root);
    Ok(host)
}

#[cfg(test)]
#[path = "workerd_c2_controls_test.rs"]
mod tests;

#[cfg(test)]
#[path = "allowed_web_origins_test.rs"]
mod allowed_web_origins_tests;
