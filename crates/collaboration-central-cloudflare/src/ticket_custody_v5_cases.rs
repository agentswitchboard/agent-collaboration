//! Step 10 (V5, Dispositions F9 & F10) test-support handlers on real
//! `CentralObject` + `FleetRegistryObject` + `WorkerMlDsa65` + `WorkerSeedKeyWrap`
//! inside local `workerd`. Compiled ONLY with `feature = "test-support"`.

use crate::fleet_registry_object::{DoStatementStore, WorkerFleetRegistry};
use crate::runtime_crypto::{WorkerMlDsa65, WorkerSeedKeyWrap};
use crate::statement_store;
use crate::store_wire::OwnedStatement;
use crate::ticket_custody_cases::load_effective_kek_doc;
use crate::workspace_central_object::CentralObject;
use central_storage::{
    AlarmUpdate, GuardedStatement, RowExpectation, SqlValue, Statement, StatementBatch,
};
use collaboration_central_conformance::crypto_port_vectors as vectors;
use collaboration_central_core::kek_ledger::StatementStore as _;
use collaboration_central_core::ticket_key_custody::{
    TicketKeyCustodyError, stage_ticket_signing_key_with_seed,
};
use collaboration_central_core::ticket_key_envelope::{
    ENVELOPE_V1_AAD_PREFIX, ENVELOPE_V1_BYTES, EnvelopeAadInputs, EnvelopeCustodyError,
    KekDocument, StoredTicketKeyRow, TICKET_KEY_ALGORITHM, TICKET_KEY_PURPOSE, UnwrapBoundaryStage,
    build_envelope_v1_aad, parse_envelope_v1_with_trace, seal_signing_seed,
    seal_signing_seed_with_fixed_nonce, unwrap_and_derive_signing_key_with_trace,
};
use fleet_identity_protocol::OrganizationId;
use fleet_runtime_ports::{
    Aes256GcmKekMaterial, Aes256GcmKeyWrap as _, KeyWrapFailure, MlDsa65Seed, WrappedSeed,
};
use serde::{Deserialize, Serialize};
use worker::{Request, Response, Result};
use zeroize::Zeroizing;

const KEK_ID_2: &str = "0195c1e0-0000-7000-8000-000000000002";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct V5EnvelopeCheckRequest {
    tokio_sealed_envelope: Vec<u8>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct OrderedBoundaryWitness {
    case: String,
    error: EnvelopeCustodyError,
    stages: Vec<UnwrapBoundaryStage>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct V5EnvelopeCheckResponse {
    aad_matches_pinned: bool,
    fixed_nonce_seal_matches_pinned: bool,
    pinned_open_stages: Vec<UnwrapBoundaryStage>,
    pinned_open_matches_public_key: bool,
    tokio_envelope_open_matches_public_key: bool,
    boundary_witnesses: Vec<OrderedBoundaryWitness>,
    pinned_aad_swaps_refused: Vec<String>,
    tokio_aad_swaps_refused: Vec<String>,
    worker_sealed_envelope: Vec<u8>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CorruptRowKekIdBody {
    kid: String,
    kek_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct KidBody {
    kid: String,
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
struct KeyNullsJson {
    wrapped_seed_is_null: bool,
    kek_id_is_null: bool,
    lifecycle: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LogicalCellDump {
    column: String,
    kind: String,
    bytes: Vec<u8>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LogicalTableDump {
    table: String,
    row_count: usize,
    cells: Vec<LogicalCellDump>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LogicalDumpResponse {
    scope: String,
    unobserved: Vec<String>,
    tables: Vec<LogicalTableDump>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SeedPositiveControlBody {
    row_id: String,
    blob_payload: Vec<u8>,
    text_payload: String,
}

fn pinned_vector_kek_doc() -> KekDocument {
    // Canonical unpadded base64url of `vectors::ENVELOPE_V1_KEK` (`0x40..=0x5f`).
    const ENVELOPE_V1_KEK_B64URL: &str = "QEFCQ0RFRkdISUpLTE1OT1BRUlNUVVZXWFlaW1xdXl8";
    let kek_id = std::str::from_utf8(&vectors::ENVELOPE_V1_KEK_ID_ASCII).unwrap_or_default();
    let raw = format!(
        r#"[{{"kek_id":"{kek_id}","generation":1,"key_b64url":"{ENVELOPE_V1_KEK_B64URL}","role":"write"}}]"#,
    );
    KekDocument::parse_json(&raw).unwrap_or_else(|_| unreachable_pinned())
}

#[expect(
    clippy::panic,
    reason = "pinned test vector JSON is constant and valid"
)]
fn unreachable_pinned() -> ! {
    panic!("pinned vector kek doc failed to parse")
}

fn aad_swap_variants(
    kek_id_str: &str,
    org_str: &str,
    kid_str: &str,
) -> Vec<(&'static str, Vec<u8>)> {
    let mut bad_aead = Vec::new();
    bad_aead.extend_from_slice(ENVELOPE_V1_AAD_PREFIX);
    bad_aead.push(0x01);
    for f in [
        "chacha20-poly1305",
        kek_id_str,
        org_str,
        kid_str,
        TICKET_KEY_ALGORITHM,
        TICKET_KEY_PURPOSE,
    ] {
        let len = u32::try_from(f.len()).unwrap_or(u32::MAX);
        bad_aead.extend_from_slice(&len.to_be_bytes());
        bad_aead.extend_from_slice(f.as_bytes());
    }
    vec![
        ("aead", bad_aead),
        (
            "kek_id",
            build_envelope_v1_aad(&EnvelopeAadInputs {
                kek_id: KEK_ID_2,
                organization_id: org_str,
                kid: kid_str,
                algorithm: TICKET_KEY_ALGORITHM,
                key_purpose: TICKET_KEY_PURPOSE,
            }),
        ),
        (
            "organization_id",
            build_envelope_v1_aad(&EnvelopeAadInputs {
                kek_id: kek_id_str,
                organization_id: "0195c1e0-0000-7000-8000-000000000999",
                kid: kid_str,
                algorithm: TICKET_KEY_ALGORITHM,
                key_purpose: TICKET_KEY_PURPOSE,
            }),
        ),
        (
            "kid",
            build_envelope_v1_aad(&EnvelopeAadInputs {
                kek_id: kek_id_str,
                organization_id: org_str,
                kid: "0195c1e0-0000-7000-8000-000000000998",
                algorithm: TICKET_KEY_ALGORITHM,
                key_purpose: TICKET_KEY_PURPOSE,
            }),
        ),
        (
            "algorithm",
            build_envelope_v1_aad(&EnvelopeAadInputs {
                kek_id: kek_id_str,
                organization_id: org_str,
                kid: kid_str,
                algorithm: "Ed25519",
                key_purpose: TICKET_KEY_PURPOSE,
            }),
        ),
        (
            "key_purpose",
            build_envelope_v1_aad(&EnvelopeAadInputs {
                kek_id: kek_id_str,
                organization_id: org_str,
                kid: kid_str,
                algorithm: TICKET_KEY_ALGORITHM,
                key_purpose: "other_purpose",
            }),
        ),
    ]
}

async fn run_v5_envelope_checks(req: V5EnvelopeCheckRequest) -> Result<V5EnvelopeCheckResponse> {
    let kek_id_str = std::str::from_utf8(&vectors::ENVELOPE_V1_KEK_ID_ASCII)
        .map_err(|err| worker::Error::RustError(err.to_string()))?;
    let org_str = std::str::from_utf8(&vectors::ENVELOPE_V1_ORGANIZATION_ID_ASCII)
        .map_err(|err| worker::Error::RustError(err.to_string()))?;
    let kid_str = std::str::from_utf8(&vectors::ENVELOPE_V1_KID_ASCII)
        .map_err(|err| worker::Error::RustError(err.to_string()))?;
    let org: OrganizationId = serde_json::from_str(&format!("\"{org_str}\""))
        .map_err(|err| worker::Error::RustError(err.to_string()))?;
    let keks = pinned_vector_kek_doc();

    let aad = build_envelope_v1_aad(&EnvelopeAadInputs {
        kek_id: kek_id_str,
        organization_id: org_str,
        kid: kid_str,
        algorithm: TICKET_KEY_ALGORITHM,
        key_purpose: TICKET_KEY_PURPOSE,
    });
    let aad_matches_pinned = aad.as_slice() == vectors::ENVELOPE_V1_AAD;

    let seed = MlDsa65Seed::from_secret_bytes(Zeroizing::new(vectors::ML_DSA_65_FIXED_SEED));
    let fixed_sealed = seal_signing_seed_with_fixed_nonce(
        &WorkerMlDsa65,
        &WorkerSeedKeyWrap,
        &keks,
        &org,
        kid_str,
        &seed,
        vectors::ENVELOPE_V1_NONCE,
    )
    .await
    .map_err(|err| worker::Error::RustError(err.to_string()))?;
    let fixed_nonce_seal_matches_pinned =
        fixed_sealed.envelope_bytes() == &vectors::ENVELOPE_V1_BYTES;

    let valid_row = StoredTicketKeyRow {
        kid: kid_str,
        organization_id: org_str,
        key_purpose: TICKET_KEY_PURPOSE,
        algorithm: TICKET_KEY_ALGORITHM,
        public_key: &vectors::ML_DSA_65_FIXED_SEED_PUBLIC_RAW,
        wrapped_seed: &vectors::ENVELOPE_V1_BYTES,
        kek_id: kek_id_str,
    };
    let mut pinned_open_stages = Vec::new();
    let pinned_validated = unwrap_and_derive_signing_key_with_trace(
        &WorkerMlDsa65,
        &WorkerSeedKeyWrap,
        &keks,
        &org,
        &valid_row,
        &mut |s| pinned_open_stages.push(s),
    )
    .await
    .map_err(|err| worker::Error::RustError(err.to_string()))?;
    let pinned_open_matches_public_key =
        pinned_validated.derived_public_key() == &vectors::ML_DSA_65_FIXED_SEED_PUBLIC_RAW;

    let tokio_row = StoredTicketKeyRow {
        wrapped_seed: &req.tokio_sealed_envelope,
        ..valid_row
    };
    let mut noop = |_s: UnwrapBoundaryStage| {};
    let tokio_validated = unwrap_and_derive_signing_key_with_trace(
        &WorkerMlDsa65,
        &WorkerSeedKeyWrap,
        &keks,
        &org,
        &tokio_row,
        &mut noop,
    )
    .await
    .map_err(|err| worker::Error::RustError(err.to_string()))?;
    let tokio_envelope_open_matches_public_key =
        tokio_validated.derived_public_key() == &vectors::ML_DSA_65_FIXED_SEED_PUBLIC_RAW;

    // Ordered boundary witnesses on real workerd (F9).
    let mut boundary_witnesses = Vec::new();
    for (label, bad_env, bad_row_kek) in [
        (
            "short-envelope-98",
            vectors::ENVELOPE_V1_BYTES[..98].to_vec(),
            kek_id_str,
        ),
        (
            "bad-version-byte",
            {
                let mut b = vectors::ENVELOPE_V1_BYTES.to_vec();
                if let Some(first) = b.first_mut() {
                    *first = 0x02;
                }
                b
            },
            kek_id_str,
        ),
        (
            "bad-aead-byte",
            {
                let mut b = vectors::ENVELOPE_V1_BYTES.to_vec();
                if let Some(second) = b.get_mut(1) {
                    *second = 0x02;
                }
                b
            },
            kek_id_str,
        ),
        (
            "bad-kek-id-len-byte",
            {
                let mut b = vectors::ENVELOPE_V1_BYTES.to_vec();
                if let Some(third) = b.get_mut(2) {
                    *third = 0x23;
                }
                b
            },
            kek_id_str,
        ),
        (
            "uppercase-header-kek-id",
            {
                let mut b = vectors::ENVELOPE_V1_BYTES.to_vec();
                if let Some(slice) = b.get_mut(3..39) {
                    slice.copy_from_slice(kek_id_str.to_uppercase().as_bytes());
                }
                b
            },
            kek_id_str,
        ),
        (
            "row-header-kek-id-mismatch",
            vectors::ENVELOPE_V1_BYTES.to_vec(),
            KEK_ID_2,
        ),
    ] {
        let mut stages = Vec::new();
        let row = StoredTicketKeyRow {
            wrapped_seed: &bad_env,
            kek_id: bad_row_kek,
            ..valid_row
        };
        let err = unwrap_and_derive_signing_key_with_trace(
            &WorkerMlDsa65,
            &WorkerSeedKeyWrap,
            &keks,
            &org,
            &row,
            &mut |s| stages.push(s),
        )
        .await
        .err()
        .unwrap_or(EnvelopeCustodyError::CryptoFailure);
        boundary_witnesses.push(OrderedBoundaryWitness {
            case: label.to_owned(),
            error: err,
            stages,
        });
    }

    // All 6 AAD swaps refused against BOTH pinned vector and foreign Tokio-sealed envelope.
    let kek_handle = WorkerSeedKeyWrap
        .import_kek(Aes256GcmKekMaterial::from_secret_bytes(Zeroizing::new(
            vectors::ENVELOPE_V1_KEK,
        )))
        .await
        .map_err(|err| worker::Error::RustError(format!("import kek: {err:?}")))?;
    let pinned_wrapped = WrappedSeed::from_parts(
        vectors::ENVELOPE_V1_NONCE,
        vectors::ENVELOPE_V1_CIPHERTEXT_AND_TAG,
    );
    let mut dummy_trace = |_s: UnwrapBoundaryStage| {};
    let tokio_parsed = parse_envelope_v1_with_trace(&req.tokio_sealed_envelope, &mut dummy_trace)
        .map_err(|err| worker::Error::RustError(err.to_string()))?;

    let mut pinned_aad_swaps_refused = Vec::new();
    let mut tokio_aad_swaps_refused = Vec::new();
    for (field, swapped_aad) in aad_swap_variants(kek_id_str, org_str, kid_str) {
        if matches!(
            WorkerSeedKeyWrap
                .open_seed(&kek_handle, &pinned_wrapped, &swapped_aad)
                .await,
            Err(KeyWrapFailure::Unauthenticated)
        ) {
            pinned_aad_swaps_refused.push(field.to_owned());
        }
        if matches!(
            WorkerSeedKeyWrap
                .open_seed(&kek_handle, &tokio_parsed.wrapped_seed, &swapped_aad)
                .await,
            Err(KeyWrapFailure::Unauthenticated)
        ) {
            tokio_aad_swaps_refused.push(field.to_owned());
        }
    }

    // Fresh production-nonce seal in workerd for Tokio to open and swap-test in reverse.
    let worker_sealed = seal_signing_seed(
        &WorkerMlDsa65,
        &WorkerSeedKeyWrap,
        &keks,
        &org,
        kid_str,
        &seed,
    )
    .await
    .map_err(|err| worker::Error::RustError(err.to_string()))?;
    assert_eq!(worker_sealed.envelope_bytes().len(), ENVELOPE_V1_BYTES);

    Ok(V5EnvelopeCheckResponse {
        aad_matches_pinned,
        fixed_nonce_seal_matches_pinned,
        pinned_open_stages,
        pinned_open_matches_public_key,
        tokio_envelope_open_matches_public_key,
        boundary_witnesses,
        pinned_aad_swaps_refused,
        tokio_aad_swaps_refused,
        worker_sealed_envelope: worker_sealed.envelope_bytes().to_vec(),
    })
}

async fn run_logical_dump(central: &CentralObject) -> Result<LogicalDumpResponse> {
    let conn = central.connection_ref();
    let tables_outcome = statement_store::read(
        conn,
        OwnedStatement {
            sql: "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name".to_owned(),
            args: Vec::new(),
        },
    )
    .await
    .map_err(|err| worker::Error::RustError(err.to_string()))?;

    let mut tables = Vec::with_capacity(tables_outcome.rows.len());
    for table_row in tables_outcome.rows {
        let Some(SqlValue::Text(table_name)) = table_row.first() else {
            continue;
        };
        if !table_name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            continue;
        }
        let rows_outcome = statement_store::read(
            conn,
            OwnedStatement {
                sql: format!("SELECT * FROM \"{table_name}\""),
                args: Vec::new(),
            },
        )
        .await
        .map_err(|err| worker::Error::RustError(err.to_string()))?;
        let mut cells = Vec::new();
        for row in &rows_outcome.rows {
            for (idx, val) in row.iter().enumerate() {
                let col_name = rows_outcome
                    .columns
                    .get(idx)
                    .cloned()
                    .unwrap_or_else(|| format!("col_{idx}"));
                match val {
                    SqlValue::Blob(bytes) => cells.push(LogicalCellDump {
                        column: col_name,
                        kind: "blob".to_owned(),
                        bytes: bytes.clone(),
                    }),
                    SqlValue::Text(text) => cells.push(LogicalCellDump {
                        column: col_name,
                        kind: "text".to_owned(),
                        bytes: text.as_bytes().to_vec(),
                    }),
                    SqlValue::Null | SqlValue::Integer(_) => {}
                }
            }
        }
        tables.push(LogicalTableDump {
            table: table_name.clone(),
            row_count: rows_outcome.rows.len(),
            cells,
        });
    }

    Ok(LogicalDumpResponse {
        scope: "logical-do-sqlite-only".to_owned(),
        unobserved: vec![
            "do-physical-storage".to_owned(),
            "do-pitr".to_owned(),
            "do-backups".to_owned(),
        ],
        tables,
    })
}

/// Handles Step 10 V5 operations on `/test/ticket-custody/<op>`.
pub(crate) async fn handle_v5_op(
    central: &CentralObject,
    store: &DoStatementStore<'_>,
    organization: &OrganizationId,
    op: &str,
    mut request: Request,
) -> Result<std::result::Result<Response, Request>> {
    let ledger = WorkerFleetRegistry::new(central.env_ref().clone());
    let clock = central.clock_ref();
    let ids = central.link_ids_ref();

    let response = match op {
        "v5-envelope-checks" => {
            let body: V5EnvelopeCheckRequest = request.json().await?;
            let result = run_v5_envelope_checks(body).await?;
            Response::from_json(&result)?
        }
        "stage-key-with-fixed-seed" => {
            let keks = match load_effective_kek_doc(central) {
                Ok(doc) => doc,
                Err(_) => {
                    return Ok(Ok(Response::from_json(&Err::<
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
            let seed =
                MlDsa65Seed::from_secret_bytes(Zeroizing::new(vectors::ML_DSA_65_FIXED_SEED));
            let res = stage_ticket_signing_key_with_seed(
                store,
                &ledger,
                &WorkerMlDsa65,
                &WorkerSeedKeyWrap,
                &keks,
                organization,
                clock,
                ids,
                seed,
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
        "corrupt-row-kek-id" => {
            let body: CorruptRowKekIdBody = request.json().await?;
            let _ = store
                .run_batch(StatementBatch {
                    statements: vec![GuardedStatement {
                        statement: Statement {
                            sql: "UPDATE ticket_signing_keys SET kek_id = ? WHERE id = ?",
                            args: vec![SqlValue::Text(body.kek_id), SqlValue::Text(body.kid)],
                        },
                        expect: RowExpectation::Exactly(1),
                    }],
                    alarm: AlarmUpdate::Unchanged,
                })
                .await
                .map_err(|err| worker::Error::RustError(err.to_string()))?;
            Response::from_json(&true)?
        }
        "inspect-cache-contains" => {
            let body: KidBody = request.json().await?;
            let contains = central
                .ticket_custody_state()
                .owner_cache
                .contains_kid(&body.kid);
            Response::from_json(&contains)?
        }
        "corrupt-public-key" => {
            let body: KidBody = request.json().await?;
            let out = store
                .read(Statement {
                    sql: "SELECT public_key FROM ticket_signing_keys WHERE id = ?",
                    args: vec![SqlValue::Text(body.kid.clone())],
                })
                .await
                .map_err(|err| worker::Error::RustError(err.to_string()))?;
            let Some(SqlValue::Blob(mut pk)) = out.rows.first().and_then(|r| r.first()).cloned()
            else {
                return Ok(Ok(Response::error("key not found", 404)?));
            };
            if let Some(first) = pk.first_mut() {
                *first ^= 0x80;
            }
            let _ = store
                .run_batch(StatementBatch {
                    statements: vec![GuardedStatement {
                        statement: Statement {
                            sql: "UPDATE ticket_signing_keys SET public_key = ? WHERE id = ?",
                            args: vec![SqlValue::Blob(pk), SqlValue::Text(body.kid)],
                        },
                        expect: RowExpectation::Exactly(1),
                    }],
                    alarm: AlarmUpdate::Unchanged,
                })
                .await
                .map_err(|err| worker::Error::RustError(err.to_string()))?;
            Response::from_json(&true)?
        }
        "inspect-key-nulls" => {
            let body: KidBody = request.json().await?;
            let out = store
                .read(Statement {
                    sql: "SELECT wrapped_seed IS NULL, kek_id IS NULL, lifecycle FROM ticket_signing_keys WHERE id = ?",
                    args: vec![SqlValue::Text(body.kid)],
                })
                .await
                .map_err(|err| worker::Error::RustError(err.to_string()))?;
            let Some(row) = out.rows.first() else {
                return Ok(Ok(Response::error("key not found", 404)?));
            };
            let wrapped_seed_is_null =
                matches!(row.first(), Some(SqlValue::Integer(v)) if v.get() == 1);
            let kek_id_is_null = matches!(row.get(1), Some(SqlValue::Integer(v)) if v.get() == 1);
            let lifecycle = match row.get(2) {
                Some(SqlValue::Text(s)) => s.clone(),
                _ => String::new(),
            };
            Response::from_json(&KeyNullsJson {
                wrapped_seed_is_null,
                kek_id_is_null,
                lifecycle,
            })?
        }
        "logical-dump" => {
            let dump = run_logical_dump(central).await?;
            Response::from_json(&dump)?
        }
        "seed-positive-control" => {
            let body: SeedPositiveControlBody = request.json().await?;
            let now_rfc = "2026-12-08T00:00:00.000Z";
            let _ = store
                .run_batch(StatementBatch {
                    statements: vec![GuardedStatement {
                        statement: Statement {
                            sql: "INSERT INTO ticket_signing_keys (id, organization_id, key_purpose, algorithm, lifecycle, lifecycle_generation, public_key, wrapped_seed, kek_id, last_issued_expires_at_ms, staged_at_ms, created_at, updated_at) VALUES (?, ?, ?, ?, 'retired', 1, ?, ?, ?, NULL, 0, ?, ?)",
                            args: vec![
                                SqlValue::Text(body.row_id),
                                SqlValue::Text(organization.as_str().to_owned()),
                                SqlValue::Text(TICKET_KEY_PURPOSE.to_owned()),
                                SqlValue::Text(TICKET_KEY_ALGORITHM.to_owned()),
                                SqlValue::Blob(vec![0u8; 4]),
                                SqlValue::Blob(body.blob_payload),
                                SqlValue::Text(body.text_payload),
                                SqlValue::Text(now_rfc.to_owned()),
                                SqlValue::Text(now_rfc.to_owned()),
                            ],
                        },
                        expect: RowExpectation::Exactly(1),
                    }],
                    alarm: AlarmUpdate::Unchanged,
                })
                .await
                .map_err(|err| worker::Error::RustError(err.to_string()))?;
            Response::from_json(&true)?
        }
        _ => return Ok(Err(request)),
    };
    Ok(Ok(response))
}
