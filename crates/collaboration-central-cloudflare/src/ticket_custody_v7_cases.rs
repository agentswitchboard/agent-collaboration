//! Step 9 (V7, F7 & F8) test-support handlers on real `CentralObject` +
//! `FleetRegistryObject` + `WorkerMlDsa65` + `WorkerSeedKeyWrap` in `workerd`.
//! Compiled ONLY with `feature = "test-support"`.

use crate::fleet_registry_object::{DoStatementStore, WorkerFleetRegistry};
use crate::runtime_crypto::{WorkerMlDsa65, WorkerMlDsa65SigningKey, WorkerSeedKeyWrap};
use crate::ticket_custody_cases::{PauseGate, load_effective_kek_doc};
use crate::workspace_central_object::CentralObject;
use central_storage::{SqlValue, Statement};
use collaboration_central_core::kek_ledger::StatementStore as _;
use collaboration_central_core::ticket_key_custody::{
    MachineId, PersonId, TicketIssuanceClaims, TicketKeyCustodyError, TicketKeyLifecycle,
    TicketKeyOwnerCache, TicketWorkspaceId, WorkspaceGrant, WorkspacePermissions,
    activate_ticket_signing_key_with_fault, grace_ticket_signing_key,
    issue_workspace_capability_ticket_with_hooks, list_revocation_log,
    read_validated_key_set_snapshot_with_hook, retire_ticket_signing_key_with_fault,
    revoke_ticket_signing_key_with_fault, stage_ticket_signing_key_with_fault,
};
use collaboration_central_core::ticket_key_envelope::EnvelopeCustodyError;
use fleet_identity_protocol::OrganizationId;
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use worker::{Request, Response, Result};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StageKeyBody {
    #[serde(default)]
    inject_fault: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct KeyOpBody {
    kid: String,
    #[serde(default)]
    inject_fault: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PauseSlotBody {
    slot: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct IssueTicketBody {
    person_id: String,
    machine_id: String,
    workspace_id: String,
    issued_at_ms: u64,
    expires_at_ms: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct StagedKeyJson {
    kid: String,
    kek_id: String,
    derived_public_key_bytes: Vec<u8>,
    log_seq: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct IssuedTicketJson {
    token: String,
    kid: String,
    lifecycle_at_release: TicketKeyLifecycle,
    derived_public_key_bytes: Vec<u8>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SnapshotKeyJson {
    kid: String,
    lifecycle: TicketKeyLifecycle,
    derived_public_key_bytes: Vec<u8>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SnapshotResponseJson {
    cut_seq: i64,
    key_set_generation: u64,
    keys: Vec<SnapshotKeyJson>,
}

fn select_gate<'a>(central: &'a CentralObject, slot: &str) -> Option<&'a PauseGate> {
    let state = central.ticket_custody_state();
    match slot {
        "commit" => Some(&state.commit_pause),
        "reserve" => Some(&state.reserve_pause),
        "signRelease" => Some(&state.sign_release_pause),
        "snapshot" => Some(&state.snapshot_pause),
        "txHold" => Some(&state.tx_hold_pause),
        _ => None,
    }
}

fn parse_uuid_bytes(raw: &str) -> std::result::Result<[u8; 16], TicketKeyCustodyError> {
    Uuid::parse_str(raw)
        .map(|u| *u.as_bytes())
        .map_err(|_| TicketKeyCustodyError::InvalidTicketClaims)
}

/// Handles Step 9 V7 operations on `/test/ticket-custody/<op>`, returning
/// `Ok(Some(response))` if matched or `Ok(None)` if unknown.
pub(crate) async fn handle_v7_op(
    central: &CentralObject,
    store: &DoStatementStore<'_>,
    organization: &OrganizationId,
    op: &str,
    mut request: Request,
) -> Result<Option<Response>> {
    let state = central.ticket_custody_state();
    let ledger = WorkerFleetRegistry::new(central.env_ref().clone());
    let clock = central.clock_ref();
    let ids = central.link_ids_ref();
    let cache: &TicketKeyOwnerCache<WorkerMlDsa65SigningKey> = &state.owner_cache;

    let response = match op {
        "arm-pause" => {
            let body: PauseSlotBody = request.json().await?;
            let Some(gate) = select_gate(central, &body.slot) else {
                return Ok(Some(Response::error("unknown pause slot", 400)?));
            };
            gate.arm();
            Response::from_json(&true)?
        }
        "wait-paused" => {
            let body: PauseSlotBody = request.json().await?;
            let Some(gate) = select_gate(central, &body.slot) else {
                return Ok(Some(Response::error("unknown pause slot", 400)?));
            };
            gate.wait_paused().await;
            Response::from_json(&true)?
        }
        "release-pause" => {
            let body: PauseSlotBody = request.json().await?;
            let Some(gate) = select_gate(central, &body.slot) else {
                return Ok(Some(Response::error("unknown pause slot", 400)?));
            };
            Response::from_json(&gate.release())?
        }
        "hold-tx" => {
            let _guard = central.custody_tx_gate().lock().await;
            state.tx_hold_pause.take_future().await;
            Response::from_json(&true)?
        }
        "stage-key" => {
            let body: StageKeyBody = request.json().await?;
            let keks = match load_effective_kek_doc(central) {
                Ok(doc) => doc,
                Err(_) => {
                    return Ok(Some(Response::from_json(&Err::<
                        StagedKeyJson,
                        TicketKeyCustodyError,
                    >(
                        TicketKeyCustodyError::Custody {
                            kid: String::new(),
                            error: EnvelopeCustodyError::KekUnavailable,
                        },
                    ))?));
                }
            };
            let res = stage_ticket_signing_key_with_fault(
                store,
                &ledger,
                &WorkerMlDsa65,
                &WorkerSeedKeyWrap,
                &keks,
                organization,
                clock,
                ids,
                body.inject_fault,
            )
            .await
            .map(|r| StagedKeyJson {
                kid: r.kid,
                kek_id: r.kek_id.as_str().to_owned(),
                derived_public_key_bytes: r.derived_public_key.to_vec(),
                log_seq: r.log_seq,
            });
            Response::from_json(&res)?
        }
        "activate-key" => {
            let body: KeyOpBody = request.json().await?;
            let res = activate_ticket_signing_key_with_fault(
                store,
                organization,
                &body.kid,
                clock,
                ids,
                body.inject_fault,
            )
            .await;
            Response::from_json(&res)?
        }
        "grace-key" => {
            let body: KeyOpBody = request.json().await?;
            let res = grace_ticket_signing_key(store, organization, &body.kid, clock, ids).await;
            Response::from_json(&res)?
        }
        "retire-key" => {
            let body: KeyOpBody = request.json().await?;
            let res = retire_ticket_signing_key_with_fault(
                store,
                Some(cache),
                organization,
                &body.kid,
                clock,
                ids,
                body.inject_fault,
            )
            .await;
            Response::from_json(&res)?
        }
        "revoke-key" => {
            let body: KeyOpBody = request.json().await?;
            let res = revoke_ticket_signing_key_with_fault(
                store,
                Some(cache),
                organization,
                &body.kid,
                clock,
                ids,
                body.inject_fault,
            )
            .await;
            Response::from_json(&res)?
        }
        "list-revocation-log" => {
            let res = list_revocation_log(store).await;
            Response::from_json(&res)?
        }
        "read-watermark" => {
            let body: KeyOpBody = request.json().await?;
            let outcome = store
                .read(Statement {
                    sql: "SELECT last_issued_expires_at_ms FROM ticket_signing_keys WHERE id = ?",
                    args: vec![SqlValue::Text(body.kid)],
                })
                .await
                .map_err(|err| worker::Error::RustError(err.to_string()))?;
            let watermark = match outcome.rows.first().and_then(|r| r.first()) {
                Some(SqlValue::Integer(v)) => Some(v.get()),
                _ => None,
            };
            Response::from_json(&watermark)?
        }
        "cache-state" => {
            let body: KeyOpBody = request.json().await?;
            Response::from_json(&serde_json::json!({
                "cached": cache.contains_kid(&body.kid),
            }))?
        }
        "issue-ticket" => {
            let body: IssueTicketBody = request.json().await?;
            let keks = match load_effective_kek_doc(central) {
                Ok(doc) => doc,
                Err(_) => {
                    return Ok(Some(Response::from_json(&Err::<
                        IssuedTicketJson,
                        TicketKeyCustodyError,
                    >(
                        TicketKeyCustodyError::Custody {
                            kid: String::new(),
                            error: EnvelopeCustodyError::KekUnavailable,
                        },
                    ))?));
                }
            };
            let claims = match (
                parse_uuid_bytes(&body.person_id).and_then(|b| {
                    PersonId::from_bytes(b).map_err(|_| TicketKeyCustodyError::InvalidTicketClaims)
                }),
                parse_uuid_bytes(&body.machine_id).and_then(|b| {
                    MachineId::from_bytes(b).map_err(|_| TicketKeyCustodyError::InvalidTicketClaims)
                }),
                parse_uuid_bytes(&body.workspace_id).and_then(|b| {
                    TicketWorkspaceId::from_bytes(b)
                        .map_err(|_| TicketKeyCustodyError::InvalidTicketClaims)
                }),
                WorkspacePermissions::from_byte(0b0000_0001)
                    .map_err(|_| TicketKeyCustodyError::InvalidTicketClaims),
            ) {
                (Ok(person_id), Ok(machine_id), Ok(workspace_id), Ok(permissions)) => {
                    TicketIssuanceClaims {
                        person_id,
                        machine_id,
                        issued_at_ms: body.issued_at_ms,
                        expires_at_ms: body.expires_at_ms,
                        organization_revision: 1,
                        person_revision: 1,
                        grants: vec![WorkspaceGrant {
                            workspace_id,
                            permissions,
                            workspace_auth_epoch: 1,
                            allowance_generation: 1,
                        }],
                    }
                }
                _ => {
                    return Ok(Some(Response::from_json(&Err::<
                        IssuedTicketJson,
                        TicketKeyCustodyError,
                    >(
                        TicketKeyCustodyError::InvalidTicketClaims,
                    ))?));
                }
            };
            let h1 = state.reserve_pause.take_future();
            let h2 = state.sign_release_pause.take_future();
            let res = issue_workspace_capability_ticket_with_hooks(
                store,
                Some(cache),
                &WorkerMlDsa65,
                &WorkerSeedKeyWrap,
                &keks,
                organization,
                &claims,
                clock,
                ids,
                h1,
                h2,
            )
            .await
            .map(|issued| IssuedTicketJson {
                token: issued.token,
                kid: issued.kid,
                lifecycle_at_release: issued.lifecycle_at_release,
                derived_public_key_bytes: issued.derived_public_key.to_vec(),
            });
            Response::from_json(&res)?
        }
        "snapshot-key-set" => {
            let keks = match load_effective_kek_doc(central) {
                Ok(doc) => doc,
                Err(_) => {
                    return Ok(Some(Response::from_json(&Err::<
                        SnapshotResponseJson,
                        TicketKeyCustodyError,
                    >(
                        TicketKeyCustodyError::Custody {
                            kid: String::new(),
                            error: EnvelopeCustodyError::KekUnavailable,
                        },
                    ))?));
                }
            };
            let hook = state.snapshot_pause.take_future();
            let res = read_validated_key_set_snapshot_with_hook(
                store,
                Some(cache),
                &WorkerMlDsa65,
                &WorkerSeedKeyWrap,
                &keks,
                organization,
                hook,
            )
            .await
            .map(|snap| SnapshotResponseJson {
                cut_seq: snap.cut_seq,
                key_set_generation: snap.key_set.generation(),
                keys: snap
                    .derived_keys
                    .into_iter()
                    .map(|(kid, lifecycle, pk)| SnapshotKeyJson {
                        kid,
                        lifecycle,
                        derived_public_key_bytes: pk.to_vec(),
                    })
                    .collect(),
            });
            Response::from_json(&res)?
        }
        _ => return Ok(None),
    };
    Ok(Some(response))
}
