//! Test-support entry for the probe machine on a real host (P9). No production
//! route or table reaches it; the machine itself lives in engine::probe_machine.
pub use crate::engine::probe_machine::{
    EngineProbe, ProbeEffect, ProbeEvent, ProbeRefusal, ProbeState,
};
use central_engine_model::EngineTime;
pub use central_engine_model::{InstanceKey, ItemFailureClass};
pub use fleet_engine::{EngineReceipt, EngineRefusal, EngineRequestOutcome};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SeedProbe {
    pub key: uuid::Uuid,
    pub group: uuid::Uuid,
    pub due: Option<EngineTime>,
    pub claim: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProbeRequest {
    pub request_id: workspace_model::RequestId,
    pub key: central_engine_model::InstanceKey,
    pub event: ProbeEvent,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SelectedProbeVerdict {
    OccurrenceCommitted,
    AttemptRecorded,
    Unchanged,
    CentralStoreFailed,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SelectedProbe {
    pub key: InstanceKey,
    pub occurrence: EngineTime,
}

impl<Host: fleet_runtime_ports::CentralStore, Stores: fleet_runtime_ports::WorkspaceStores>
    crate::WorkspaceRuntime<Host, Stores>
{
    pub async fn seed_probe(
        &self,
        seed: SeedProbe,
    ) -> Result<central_storage::BatchOutcome, central_storage::StoreFailure> {
        use fleet_runtime_ports::stored_values::format_utc_millis;
        use fleet_runtime_ports::{
            guarded_statements::{any, exact, text},
            workspace_decode_error::corrupt,
        };
        if !self.alarm_organization_is_provisioned().await? {
            return Err(corrupt("signin_organization_identity.id"));
        }
        if seed.key.get_version_num() != 7 || seed.group.get_version_num() != 7 {
            return Err(corrupt("engine_probe_items.id"));
        }
        if seed.claim.is_empty()
            || seed
                .due
                .is_some_and(|time| !central_engine_model::supported_time(time))
        {
            return Err(corrupt("engine_probe_items.seed"));
        }
        let now = format_utc_millis(self.execution.now()?);
        self.execution.statement_host().run_batch(central_storage::StatementBatch {
            statements:vec![
                any("INSERT INTO engine_probe_groups(group_id,effect_count,created_at,updated_at) VALUES (?,0,?,?) ON CONFLICT(group_id) DO NOTHING",vec![text(seed.group),text(&now),text(&now)]),
                exact("INSERT INTO engine_probe_items(item_id,machine_kind,group_id,due_at,claim,state,completed_claim,send_id,connection_id,created_at,updated_at) VALUES (?,'engine_probe',?,?,?,'waiting',NULL,NULL,NULL,?,?)",
                    vec![text(seed.key),text(seed.group),seed.due.map_or(central_storage::SqlValue::Null,|due|text(format_utc_millis(due))),text(seed.claim),text(&now),text(&now)]),
            ],alarm:central_storage::AlarmUpdate::Unchanged,
        }).await
    }

    /// Apply an already selected fixture occurrence through the guarded store.
    pub async fn apply_selected_probe(&self, selected: SelectedProbe) -> SelectedProbeVerdict {
        let occurrence_ms = selected.occurrence.timestamp_millis();
        let row = central_engine_model::DueRow {
            key: selected.key,
            occurrence_ms,
            effective_due_ms: occurrence_ms,
        };
        match fleet_engine::FleetEngine::new(self)
            .apply_selected_due::<EngineProbe, _>(
                &crate::engine::probe_store::ProbeStore(self),
                row,
                "engine_probe_items.due_at",
                |occurrence| ProbeEvent::Due { occurrence },
            )
            .await
        {
            fleet_engine::MachineEventOutcome::TransitionCommitted(_) => {
                SelectedProbeVerdict::OccurrenceCommitted
            }
            fleet_engine::MachineEventOutcome::AttemptFailureRecorded(_) => {
                SelectedProbeVerdict::AttemptRecorded
            }
            fleet_engine::MachineEventOutcome::StorageFailed(_) => {
                SelectedProbeVerdict::CentralStoreFailed
            }
            fleet_engine::MachineEventOutcome::RequestItemFailed(_)
            | fleet_engine::MachineEventOutcome::SubjectMissing
            | fleet_engine::MachineEventOutcome::TransitionRefused(_)
            | fleet_engine::MachineEventOutcome::Superseded
            | fleet_engine::MachineEventOutcome::StorageAnswerLost => {
                SelectedProbeVerdict::Unchanged
            }
        }
    }

    pub async fn request_probe(
        &self,
        caller: &crate::WorkspaceCaller,
        request: ProbeRequest,
    ) -> Result<EngineRequestOutcome<ProbeState, ProbeRefusal>, central_storage::StoreFailure> {
        if !self.alarm_organization_is_provisioned().await? {
            return Err(fleet_runtime_ports::workspace_decode_error::corrupt(
                "signin_organization_identity.id",
            ));
        }
        if let Err(reason) = self
            .access()
            .admit_workspace(
                self,
                caller.caller(),
                caller.connection().attachment_ref(),
                None,
            )
            .await?
        {
            return Ok(EngineRequestOutcome::NotPermitted {
                reason: crate::applying_request_failure::probe_refusal(reason)?,
            });
        }
        let identity = match caller.caller() {
            workspace_model::Caller::Session(session) => workspace_model::Identity::AgentSession {
                session: session.clone(),
            },
            workspace_model::Caller::Person { person_id, .. } => {
                workspace_model::Identity::Person {
                    person_id: person_id.clone(),
                }
            }
        };
        let actor = self.access().resolve_identity(&identity).await?;
        let response = fleet_engine::FleetEngine::new(self)
            .run_machine_request::<EngineProbe, _>(
                &crate::engine::probe_store::ProbeStore(self),
                actor,
                request.request_id,
                request.key,
                request.event,
            )
            .await;
        if let Some(after) = response.after_reply {
            self.reply_accepted(after).await;
        }
        response.answer
    }
}
