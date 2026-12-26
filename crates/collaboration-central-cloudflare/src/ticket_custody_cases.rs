//! Test-support routes exercising real `CentralObject` + `KekLedgerObject` +
//! WebCrypto ticket-key custody on local `workerd` (pq/DEL-01 V6, V7, V5).
//! Compiled ONLY with `feature = "test-support"`.

use crate::kek_ledger_object::{
    KEK_LEDGER_BINDING, KEK_LEDGER_GLOBAL_NAME, KEK_LEDGER_TARGET_HEADER, WorkerFleetRegistry,
    load_kek_document_from_env,
};
use crate::object_location::ObjectAddress;
use crate::runtime_crypto::{WorkerMlDsa65, WorkerMlDsa65SigningKey, WorkerSeedKeyWrap};
use crate::workspace_central_object::CentralObject;
use central_storage::{
    AlarmUpdate, GuardedStatement, RowExpectation, SafeInteger, SqlValue, Statement, StatementBatch,
};
use collaboration_central_core::kek_ledger::StatementStore as _;
use collaboration_central_core::org_kek_fence::{
    OrgKekFenceError, create_and_commit_fenced_signing_key_with_hook, inspect_org_rotation_witness,
    install_org_commit_floor, read_org_floor_state, rewrap_org_signing_keys_with_hook,
    sync_org_floor_from_ledger,
};
use collaboration_central_core::ticket_key_custody::TicketKeyOwnerCache;
use collaboration_central_core::ticket_key_envelope::{
    EnvelopeCustodyError, KekDocument, KekId, StoredTicketKeyRow, unwrap_and_derive_signing_key,
};
use fleet_identity_protocol::OrganizationId;
use futures_channel::oneshot;
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::rc::Rc;
use worker::{Env, Headers, Method, Request, RequestInit, Response, Result, js_sys};

pub(crate) const TICKET_CUSTODY_PREFIX: &str = "/test-support/ticket-custody/";
pub(crate) const CENTRAL_TICKET_CUSTODY_PREFIX: &str = "/test/ticket-custody/";

#[path = "ticket_custody_v5_cases.rs"]
mod v5_cases;
#[path = "ticket_custody_v7_cases.rs"]
mod v7_cases;

#[derive(Default)]
struct PauseGateInner {
    armed: bool,
    reached: bool,
    reached_waiter: Option<oneshot::Sender<()>>,
    release_tx: Option<oneshot::Sender<()>>,
    release_rx: Option<oneshot::Receiver<()>>,
}

#[derive(Clone, Default)]
pub(crate) struct PauseGate(Rc<RefCell<PauseGateInner>>);

impl PauseGate {
    pub(crate) fn arm(&self) {
        let (tx, rx) = oneshot::channel();
        let mut gate = self.0.borrow_mut();
        gate.armed = true;
        gate.reached = false;
        gate.reached_waiter = None;
        gate.release_tx = Some(tx);
        gate.release_rx = Some(rx);
    }

    pub(crate) fn take_future(&self) -> impl std::future::Future<Output = ()> + Send + 'static {
        let taken = {
            let mut gate = self.0.borrow_mut();
            if gate.armed {
                gate.armed = false;
                gate.release_rx.take().map(|rx| (Rc::clone(&self.0), rx))
            } else {
                None
            }
        };
        worker::send::SendFuture::new(async move {
            if let Some((gate, rx)) = taken {
                {
                    let mut inner = gate.borrow_mut();
                    inner.reached = true;
                    if let Some(waiter) = inner.reached_waiter.take() {
                        let _ = waiter.send(());
                    }
                }
                let _ = rx.await;
            }
        })
    }

    pub(crate) async fn wait_paused(&self) {
        let rx = {
            let mut gate = self.0.borrow_mut();
            if gate.reached {
                return;
            }
            let (tx, rx) = oneshot::channel();
            gate.reached_waiter = Some(tx);
            rx
        };
        let _ = rx.await;
    }

    pub(crate) fn release(&self) -> bool {
        let mut gate = self.0.borrow_mut();
        gate.release_tx.take().is_some_and(|tx| tx.send(()).is_ok())
    }
}

#[derive(Default)]
pub(crate) struct TicketCustodyTestState {
    /// Shared with the organization's ticket custody, which reads it before the secret.
    kek_doc_override: Rc<RefCell<Option<String>>>,
    pub(crate) commit_pause: PauseGate,
    pub(crate) reserve_pause: PauseGate,
    pub(crate) sign_release_pause: PauseGate,
    pub(crate) snapshot_pause: PauseGate,
    pub(crate) tx_hold_pause: PauseGate,
    pub(crate) owner_cache: TicketKeyOwnerCache<WorkerMlDsa65SigningKey>,
}

impl TicketCustodyTestState {
    pub(crate) fn kek_doc_override(&self) -> Rc<RefCell<Option<String>>> {
        Rc::clone(&self.kek_doc_override)
    }
}

/// Top-level Worker router for `/test-support/ticket-custody/...`.
pub(crate) async fn route(
    mut request: Request,
    env: &Env,
) -> Result<std::result::Result<Response, Request>> {
    let path = request.path();
    let Some(rest) = path.strip_prefix(TICKET_CUSTODY_PREFIX) else {
        return Ok(Err(request));
    };
    if let Some(op) = rest.strip_prefix("ledger/") {
        let body = request.bytes().await?;
        let headers = Headers::new();
        headers.set(KEK_LEDGER_TARGET_HEADER, KEK_LEDGER_GLOBAL_NAME)?;
        headers.set("content-type", "application/json")?;
        let target_path = match op {
            "set-clock"
            | "set-unavailable"
            | "set-ledger-unavailable"
            | "refused-calls"
            | "delete-roster-organization"
            | "seed-ledger-v1"
            | "open-ledger-v1"
            | "seed-reservation-count"
            | "migrations" => {
                format!("/test/{op}")
            }
            other => format!("/{other}"),
        };
        let mut init = RequestInit::new();
        init.with_method(Method::Post)
            .with_headers(headers)
            .with_body(Some(js_sys::Uint8Array::from(body.as_slice()).into()));
        let forwarded =
            Request::new_with_init(&format!("https://kek-ledger.internal{target_path}"), &init)?;
        let stub = env
            .durable_object(KEK_LEDGER_BINDING)?
            .id_from_name(KEK_LEDGER_GLOBAL_NAME)?
            .get_stub()?;
        return Ok(Ok(stub.fetch_with_request(forwarded).await?));
    }
    if let Some(org_rest) = rest.strip_prefix("org/") {
        let Some((org_raw, op)) = org_rest.split_once('/') else {
            return Ok(Ok(Response::error("missing org custody operation", 404)?));
        };
        let org: OrganizationId =
            serde_json::from_value(serde_json::Value::String(org_raw.to_owned()))
                .map_err(|err| worker::Error::RustError(err.to_string()))?;
        let body = request.bytes().await?;
        let headers = Headers::new();
        headers.set(
            "x-central-object-address",
            &serde_json::to_string(&ObjectAddress::Central(org.clone()))?,
        )?;
        headers.set("content-type", "application/json")?;
        let mut init = RequestInit::new();
        init.with_method(Method::Post)
            .with_headers(headers)
            .with_body(Some(js_sys::Uint8Array::from(body.as_slice()).into()));
        let forwarded = Request::new_with_init(
            &format!("https://central.internal{CENTRAL_TICKET_CUSTODY_PREFIX}{op}"),
            &init,
        )?;
        let stub = env
            .durable_object("CENTRAL")?
            .id_from_name(org.as_str())?
            .get_stub()?;
        return Ok(Ok(stub.fetch_with_request(forwarded).await?));
    }
    Ok(Ok(Response::error("unknown ticket custody route", 404)?))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetClockBody {
    unix_millis: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetKekDocBody {
    kek_doc_json: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct InstallFloorBody {
    target_generation: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OldKekBody {
    old_kek_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct KidBody {
    kid: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SimulateRestoreFloorBody {
    floor_generation: u32,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CreatedKeyResponse {
    kid: String,
    kek_id: String,
    kek_generation: u32,
    reservation_id: String,
    derived_public_key_bytes: Vec<u8>,
    log_seq: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct KeySummaryRow {
    kid: String,
    kek_id: Option<String>,
    lifecycle: String,
    lifecycle_generation: i64,
}

pub(crate) fn load_effective_kek_doc(
    central: &CentralObject,
) -> std::result::Result<KekDocument, OrgKekFenceError> {
    if let Some(raw) = central
        .ticket_custody_state()
        .kek_doc_override
        .borrow()
        .as_ref()
    {
        return KekDocument::parse_json(raw).map_err(|_| OrgKekFenceError::Custody {
            error: EnvelopeCustodyError::KekUnavailable,
        });
    }
    load_kek_document_from_env(central.env_ref()).map_err(|_| OrgKekFenceError::Custody {
        error: EnvelopeCustodyError::KekUnavailable,
    })
}

/// Handles `/test/ticket-custody/<op>` inside `CentralObject::fetch`.
pub(crate) async fn handle_central(
    central: &CentralObject,
    organization: OrganizationId,
    mut request: Request,
) -> Result<Response> {
    // Even hold-tx must finish floor synchronization before it can park the transaction gate.
    let store = match central.synced_custody_store(&organization).await {
        Ok(store) => store,
        Err(_) => return Response::error("kek floor sync unavailable", 503),
    };
    let path = request.path();
    let Some(op) = path.strip_prefix(CENTRAL_TICKET_CUSTODY_PREFIX) else {
        return Response::error("unknown central ticket custody route", 404);
    };
    let state = central.ticket_custody_state();
    let ledger = WorkerFleetRegistry::new(central.env_ref().clone());
    let clock = central.clock_ref();
    let ids = central.link_ids_ref();

    match op {
        "set-clock" => {
            let body: SetClockBody = request.json().await?;
            clock.hold(body.unix_millis);
            Response::from_json(&true)
        }
        "set-kek-doc" => {
            let body: SetKekDocBody = request.json().await?;
            *state.kek_doc_override.borrow_mut() = body.kek_doc_json;
            Response::from_json(&true)
        }
        "load-kek-doc-from-env" => {
            let loaded = load_kek_document_from_env(central.env_ref())
                .map(|doc| doc.write_generation())
                .map_err(|err| err.to_string());
            Response::from_json(&loaded)
        }
        "migrations" => {
            let outcome = store
                .read(Statement {
                    sql: "SELECT version, description, success FROM _sqlx_migrations ORDER BY version",
                    args: Vec::new(),
                })
                .await;
            Response::from_json(&outcome)
        }
        "sync-floor" => {
            let res = sync_org_floor_from_ledger(&store, &ledger, &organization, clock, ids).await;
            Response::from_json(&res)
        }
        "read-floor" => {
            let res = read_org_floor_state(&store).await;
            Response::from_json(&res)
        }
        "install-floor" => {
            let body: InstallFloorBody = request.json().await?;
            let res = install_org_commit_floor(&store, body.target_generation, clock, ids).await;
            Response::from_json(&res)
        }
        "arm-commit-pause" => {
            state.commit_pause.arm();
            Response::from_json(&true)
        }
        "wait-commit-paused" => {
            state.commit_pause.wait_paused().await;
            Response::from_json(&true)
        }
        "release-commit-pause" => {
            let released = state.commit_pause.release();
            Response::from_json(&released)
        }
        "create-fenced-key" => {
            let keks = match load_effective_kek_doc(central) {
                Ok(doc) => doc,
                Err(err) => {
                    return Response::from_json(&Err::<CreatedKeyResponse, OrgKekFenceError>(err));
                }
            };
            let hook = state.commit_pause.take_future();
            let res = create_and_commit_fenced_signing_key_with_hook(
                &store,
                &ledger,
                &WorkerMlDsa65,
                &WorkerSeedKeyWrap,
                &keks,
                &organization,
                clock,
                ids,
                hook,
            )
            .await
            .map(|receipt| CreatedKeyResponse {
                kid: receipt.kid,
                kek_id: receipt.kek_id.as_str().to_owned(),
                kek_generation: receipt.kek_generation,
                reservation_id: receipt.reservation.reservation_id,
                derived_public_key_bytes: receipt.derived_public_key.to_vec(),
                log_seq: receipt.log_seq,
            });
            Response::from_json(&res)
        }
        "rewrap-keys" => {
            let body: OldKekBody = request.json().await?;
            let old_kek_id = match KekId::parse(&body.old_kek_id) {
                Ok(id) => id,
                Err(_) => {
                    return Response::from_json(&Err::<
                        collaboration_central_core::org_kek_fence::OrgRewrapReceipt,
                        OrgKekFenceError,
                    >(
                        OrgKekFenceError::Custody {
                            error: EnvelopeCustodyError::SigningKeyTampered,
                        },
                    ));
                }
            };
            let keks = match load_effective_kek_doc(central) {
                Ok(doc) => doc,
                Err(err) => {
                    return Response::from_json(&Err::<
                        collaboration_central_core::org_kek_fence::OrgRewrapReceipt,
                        OrgKekFenceError,
                    >(err));
                }
            };
            let hook = state.commit_pause.take_future();
            let res = rewrap_org_signing_keys_with_hook(
                &store,
                &ledger,
                &WorkerMlDsa65,
                &WorkerSeedKeyWrap,
                &keks,
                &organization,
                &old_kek_id,
                clock,
                hook,
            )
            .await;
            Response::from_json(&res)
        }
        "unwrap-key" => {
            let body: KidBody = request.json().await?;
            let keks = match load_effective_kek_doc(central) {
                Ok(doc) => doc,
                Err(_) => {
                    return Response::from_json(&Err::<Vec<u8>, EnvelopeCustodyError>(
                        EnvelopeCustodyError::KekUnavailable,
                    ));
                }
            };
            let outcome = store
                .read(Statement {
                    sql: "SELECT id, organization_id, key_purpose, algorithm, public_key, wrapped_seed, kek_id FROM ticket_signing_keys WHERE id = ?",
                    args: vec![SqlValue::Text(body.kid)],
                })
                .await
                .map_err(|err| worker::Error::RustError(err.to_string()))?;
            let Some(row) = outcome.rows.first() else {
                return Response::from_json(&Err::<Vec<u8>, EnvelopeCustodyError>(
                    EnvelopeCustodyError::SigningKeyTampered,
                ));
            };
            let (
                Some(SqlValue::Text(kid)),
                Some(SqlValue::Text(row_org)),
                Some(SqlValue::Text(purpose)),
                Some(SqlValue::Text(alg)),
                Some(SqlValue::Blob(pk)),
                Some(SqlValue::Blob(wrapped)),
                Some(SqlValue::Text(kek_id)),
            ) = (
                row.first(),
                row.get(1),
                row.get(2),
                row.get(3),
                row.get(4),
                row.get(5),
                row.get(6),
            )
            else {
                return Response::from_json(&Err::<Vec<u8>, EnvelopeCustodyError>(
                    EnvelopeCustodyError::SigningKeyTampered,
                ));
            };
            let stored = StoredTicketKeyRow {
                kid,
                organization_id: row_org,
                key_purpose: purpose,
                algorithm: alg,
                public_key: pk,
                wrapped_seed: wrapped,
                kek_id,
            };
            let unwrapped = unwrap_and_derive_signing_key(
                &WorkerMlDsa65,
                &WorkerSeedKeyWrap,
                &keks,
                &organization,
                &stored,
            )
            .await
            .map(|validated| validated.derived_public_key().to_vec());
            Response::from_json(&unwrapped)
        }
        "witness" => {
            let body: OldKekBody = request.json().await?;
            let old_kek_id = KekId::parse(&body.old_kek_id)
                .map_err(|err| worker::Error::RustError(err.to_string()))?;
            let res = inspect_org_rotation_witness(&store, &organization, &old_kek_id).await;
            Response::from_json(&res)
        }
        "list-keys" => {
            let outcome = store
                .read(Statement {
                    sql: "SELECT id, kek_id, lifecycle, lifecycle_generation FROM ticket_signing_keys WHERE organization_id = ? ORDER BY id",
                    args: vec![SqlValue::Text(organization.as_str().to_owned())],
                })
                .await
                .map_err(|err| worker::Error::RustError(err.to_string()))?;
            let mut keys = Vec::with_capacity(outcome.rows.len());
            for row in outcome.rows {
                let Some(SqlValue::Text(kid)) = row.first() else {
                    continue;
                };
                let kek_id = match row.get(1) {
                    Some(SqlValue::Text(text)) => Some(text.clone()),
                    _ => None,
                };
                let Some(SqlValue::Text(lifecycle)) = row.get(2) else {
                    continue;
                };
                let Some(SqlValue::Integer(gen_val)) = row.get(3) else {
                    continue;
                };
                keys.push(KeySummaryRow {
                    kid: kid.clone(),
                    kek_id,
                    lifecycle: lifecycle.clone(),
                    lifecycle_generation: gen_val.get(),
                });
            }
            Response::from_json(&keys)
        }
        "simulate-restore-floor" => {
            // Test-support only: resets org floor back to a snapshot's lower floor
            // (current schema, F6) while leaving KekLedgerObject untouched.
            let body: SimulateRestoreFloorBody = request.json().await?;
            let floor_val = SafeInteger::new(i64::from(body.floor_generation))
                .map_err(|err| worker::Error::RustError(err.to_string()))?;
            let batch = StatementBatch {
                statements: vec![GuardedStatement {
                    statement: Statement {
                        sql: "UPDATE org_kek_commit_floor SET kek_commit_floor_generation = ?, needs_resweep = 0 WHERE singleton_slot = 'org'",
                        args: vec![SqlValue::Integer(floor_val)],
                    },
                    expect: RowExpectation::Exactly(1),
                }],
                alarm: AlarmUpdate::Unchanged,
            };
            let outcome = store
                .run_batch(batch)
                .await
                .map_err(|err| worker::Error::RustError(err.to_string()))?;
            Response::from_json(&outcome)
        }
        other => {
            let request =
                match v5_cases::handle_v5_op(central, &store, &organization, other, request).await?
                {
                    Ok(response) => return Ok(response),
                    Err(request) => request,
                };
            if let Some(response) =
                v7_cases::handle_v7_op(central, &store, &organization, other, request).await?
            {
                return Ok(response);
            }
            Response::error("unknown central ticket custody op", 404)
        }
    }
}
