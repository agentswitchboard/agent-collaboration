//! Translate between the person link and the organization's engine administration.
use crate::{
    AdminRefusal, WorkspaceRuntime,
    engine_admin_types::{
        EngineAdminResult, EngineAttemptAction, EngineAttemptCommand, EngineKindName,
    },
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use central_link_protocol::person_link_rpc::{
    EngineRepairFailureClass, EngineRepairKind, EngineRepairKindHealth, EngineRepairRetiredItem,
    OrganizationEngineRepairRefusal as Refusal, OrganizationEngineRepairReply as Reply,
    OrganizationEngineRepairRequest as Request,
};
use central_person_link::{PersonClientType, PersonSocketAttachment};
use central_storage::StoreFailure;
use fleet_engine::EngineFailureClass;
use fleet_identity_protocol::{OrganizationId, UnixMillis};
use fleet_runtime_ports::{CentralStore, WorkspaceStores, workspace_decode_error::corrupt};
use fleet_signin::{
    FleetPermission,
    authorization_floor_store::{organization_guard, person_guard},
    person_proof::{OrganizationFloor, PersonFloor, SECOND_FACTOR_WINDOW_SECONDS},
};
use serde::Serialize;
use sha2::{Digest, Sha512};
use uuid::Uuid;
use workspace_ids::RequestId;
use workspace_model::Timestamp;

fn permits_repair(connection: &PersonSocketAttachment) -> bool {
    connection.client_type() != PersonClientType::TuiGateway
        && connection.permits(FleetPermission::RepairWork)
}

impl<H: CentralStore, S: WorkspaceStores> WorkspaceRuntime<H, S> {
    pub(super) async fn read_engine_repair_on_person_link(
        &self,
        connection: &PersonSocketAttachment,
        request: Request,
    ) -> Result<Reply, StoreFailure> {
        if !permits_repair(connection) {
            return Ok(Reply::Refused {
                reason: Refusal::NotPermitted {},
            });
        }
        let plan = match request {
            Request::Health {} => self.engine_health_result().await?,
            Request::ListRetired { after, limit } => {
                self.engine_retired_result(after, limit.into()).await?
            }
            Request::Retry { .. } | Request::Discard { .. } => {
                return Err(StoreFailure::Unavailable);
            }
        };
        engine_reply(plan.result)
    }

    pub(super) async fn mutate_engine_repair_on_person_link(
        &self,
        connection: &PersonSocketAttachment,
        request: Request,
        now: Timestamp,
        organization: &OrganizationFloor,
        person: &PersonFloor,
    ) -> Result<Reply, StoreFailure> {
        if !permits_repair(connection) {
            return Ok(Reply::Refused {
                reason: Refusal::NotPermitted {},
            });
        }
        let (action, operation_id, attempt_id) = match request {
            Request::Retry {
                operation_id,
                attempt_id,
            } => (EngineAttemptAction::Retry, operation_id, attempt_id),
            Request::Discard {
                operation_id,
                attempt_id,
            } => (EngineAttemptAction::Discard, operation_id, attempt_id),
            Request::Health {} | Request::ListRetired { .. } => {
                return Err(StoreFailure::Unavailable);
            }
        };
        let org = connection.organization();
        let command = EngineAttemptCommand {
            organization_id: org.clone(),
            person_id: connection.person().clone(),
            intent_digest: engine_intent_digest(org, &operation_id, action, attempt_id)?,
            operation_id,
            attempt_id,
        };
        let guards = vec![
            organization_guard(org.as_str(), organization)?,
            person_guard(org.as_str(), connection.person().as_str(), person)?,
        ];
        engine_reply(
            self.apply_engine_attempt_in_turn(&command, action, guards, Some(connection), now)
                .await?,
        )
    }
}

fn engine_intent_digest(
    organization: &OrganizationId,
    operation_id: &RequestId,
    action: EngineAttemptAction,
    attempt_id: Uuid,
) -> Result<String, StoreFailure> {
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct EngineIntent<'a> {
        v: u8,
        operation: &'static str,
        organization: &'a OrganizationId,
        target: &'a OrganizationId,
        operation_id: &'a RequestId,
        params: EngineParams,
    }
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct EngineParams {
        attempt_id: Uuid,
    }
    let intent = EngineIntent {
        v: 1,
        operation: match action {
            EngineAttemptAction::Retry => "EngineRetry",
            EngineAttemptAction::Discard => "EngineDiscard",
        },
        organization,
        target: organization,
        operation_id,
        params: EngineParams { attempt_id },
    };
    let bytes =
        serde_json_canonicalizer::to_vec(&intent).map_err(|_| corrupt("engine_repair.intent"))?;
    Ok(URL_SAFE_NO_PAD.encode(Sha512::digest(bytes)))
}

fn engine_kind(kind: EngineKindName) -> EngineRepairKind {
    match kind {
        EngineKindName::S4aWake => EngineRepairKind::S4aWake,
        EngineKindName::S4aWakeDelivery => EngineRepairKind::S4aWakeDelivery,
        EngineKindName::WakeTimer => EngineRepairKind::WakeTimer,
        EngineKindName::AutomationTimer => EngineRepairKind::AutomationTimer,
        EngineKindName::DirectMessage => EngineRepairKind::DirectMessage,
        EngineKindName::SystemMessageExpiry => EngineRepairKind::SystemMessageExpiry,
        EngineKindName::NoticeWindow => EngineRepairKind::NoticeWindow,
        EngineKindName::S4bSchedule => EngineRepairKind::S4bSchedule,
        EngineKindName::S4bScheduleRun => EngineRepairKind::S4bScheduleRun,
        EngineKindName::WorkspaceDrain => EngineRepairKind::WorkspaceDrain,
        EngineKindName::EngineSource => EngineRepairKind::EngineSource,
    }
}
fn failure_class(class: EngineFailureClass) -> EngineRepairFailureClass {
    match class {
        EngineFailureClass::CorruptRow => EngineRepairFailureClass::CorruptRow,
        EngineFailureClass::ConstraintViolated => EngineRepairFailureClass::ConstraintViolated,
        EngineFailureClass::StatementRejected => EngineRepairFailureClass::StatementRejected,
        EngineFailureClass::Refused => EngineRepairFailureClass::Refused,
        EngineFailureClass::OtherStoreUnavailable => {
            EngineRepairFailureClass::OtherStoreUnavailable
        }
    }
}

fn wire_millis(timestamp: Timestamp) -> Result<UnixMillis, StoreFailure> {
    UnixMillis::try_from(timestamp.timestamp_millis())
        .map_err(|_| corrupt("engine_repair.timestamp"))
}

fn engine_reply(result: EngineAdminResult) -> Result<Reply, StoreFailure> {
    Ok(match result {
        EngineAdminResult::EngineHealth {
            kinds,
            alarm,
            alarm_missing,
            has_retired_wake_deliveries,
        } => Reply::Health {
            kinds: kinds
                .into_iter()
                .map(|kind| {
                    Ok(EngineRepairKindHealth {
                        kind: engine_kind(kind.kind),
                        failing: kind.failing,
                        retired: kind.retired,
                        oldest_first_failed_at_millis: kind
                            .oldest_first_failed_at
                            .map(wire_millis)
                            .transpose()?,
                        last_failure: kind.last_failure.map(failure_class),
                    })
                })
                .collect::<Result<_, StoreFailure>>()?,
            alarm_at_millis: alarm.map(wire_millis).transpose()?,
            alarm_missing,
            has_retired_wake_deliveries,
        },
        EngineAdminResult::EngineRetired { items, next } => Reply::Retired {
            items: items
                .into_iter()
                .map(|item| {
                    Ok(EngineRepairRetiredItem {
                        attempt_id: item.attempt_id,
                        kind: engine_kind(item.kind),
                        subject_key: item.subject_key,
                        failure_class: failure_class(item.failure_class),
                        count: item.count,
                        retired_at_millis: wire_millis(item.retired_at)?,
                        last_failure: item.last_failure,
                    })
                })
                .collect::<Result<_, StoreFailure>>()?,
            next,
        },
        EngineAdminResult::EngineRetried {} => Reply::Retried {},
        EngineAdminResult::EngineDiscarded {} => Reply::Discarded {},
        EngineAdminResult::Refused { reason } => Reply::Refused {
            reason: match reason {
                AdminRefusal::SecondFactorRequired => Refusal::SecondFactorRequired {
                    within_seconds: u32::try_from(SECOND_FACTOR_WINDOW_SECONDS)
                        .ok()
                        .and_then(std::num::NonZeroU32::new)
                        .ok_or(StoreFailure::Unavailable)?,
                },
                AdminRefusal::Conflict => Refusal::Conflict {},
                AdminRefusal::NotFound => Refusal::NotFound {},
                AdminRefusal::NotRetired => Refusal::NotRetired {},
                AdminRefusal::DiscardUnsupported => Refusal::DiscardUnsupported {},
                AdminRefusal::Stale => Refusal::Stale {},
                AdminRefusal::SubjectUnreadable => Refusal::SubjectUnreadable {},
                AdminRefusal::NameInUse
                | AdminRefusal::NotPermitted
                | AdminRefusal::RefreshRequired
                | AdminRefusal::AuthorizationSyncRequired
                | AdminRefusal::Expired
                | AdminRefusal::RequestTime
                | AdminRefusal::RequestReused
                | AdminRefusal::Rejected => return Err(corrupt("runtime_request_log.answer")),
            },
        },
    })
}

#[cfg(test)]
#[path = "engine_repair_test.rs"]
mod tests;
