//! Org-store monotonic KEK commit fence, sweep/re-wrap, restore handling, and
//! rotation completion checks (Track 1 v5 §4.6, V6, F5 & F6).

use crate::kek_ledger::{
    KekLedgerError, KekLedgerPort, KekReservation, StatementStore, decode_bool_col,
    decode_text_col, decode_u32_col, decode_u64_col, format_rfc3339_millis, sql_i64, sql_u32,
};
use crate::ticket_key_envelope::{
    EnvelopeCustodyError, KekDocument, KekId, SealedSigningSeed, StoredTicketKeyRow,
    TICKET_KEY_ALGORITHM, TICKET_KEY_PURPOSE, UnwrapBoundaryStage, seal_signing_seed,
    unwrap_and_derive_with_seed,
};
use central_storage::{
    AlarmUpdate, BatchOutcome, GuardedStatement, RowExpectation, SqlValue, Statement,
    StatementBatch, StoreFailure,
};
use fleet_identity_protocol::OrganizationId;
use fleet_runtime_ports::{Aes256GcmKeyWrap, Clock, IdSource, MlDsa65PublicKey, MlDsa65Signing};
use serde::{Deserialize, Serialize};
use std::future::Future;

const ENSURE_ORG_FLOOR_SQL: &str = "INSERT OR IGNORE INTO org_kek_commit_floor (id, singleton_slot, kek_commit_floor_generation, needs_resweep, created_at, updated_at) VALUES (?, 'org', ?, 0, ?, ?)";
const SYNC_ORG_FLOOR_SQL: &str = "UPDATE org_kek_commit_floor SET needs_resweep = CASE WHEN kek_commit_floor_generation < ? THEN 1 ELSE needs_resweep END, kek_commit_floor_generation = MAX(kek_commit_floor_generation, ?), updated_at = ? WHERE singleton_slot = 'org'";
const INSTALL_ORG_FLOOR_SQL: &str = "UPDATE org_kek_commit_floor SET kek_commit_floor_generation = MAX(kek_commit_floor_generation, ?), updated_at = ? WHERE singleton_slot = 'org'";
const CLEAR_NEEDS_RESWEEP_SQL: &str = "UPDATE org_kek_commit_floor SET needs_resweep = 0, updated_at = ? WHERE singleton_slot = 'org' AND kek_commit_floor_generation >= ?";
const READ_ORG_FLOOR_SQL: &str = "SELECT kek_commit_floor_generation, needs_resweep FROM org_kek_commit_floor WHERE singleton_slot = 'org'";

const FENCED_INSERT_KEY_SQL: &str = "INSERT INTO ticket_signing_keys (id, organization_id, key_purpose, algorithm, lifecycle, lifecycle_generation, public_key, wrapped_seed, kek_id, last_issued_expires_at_ms, staged_at_ms, activated_at_ms, graced_at_ms, retired_at_ms, revoked_at_ms, created_at, updated_at) SELECT ?, ?, ?, ?, 'staged', 1, ?, ?, ?, NULL, ?, NULL, NULL, NULL, NULL, ?, ? WHERE EXISTS (SELECT 1 FROM org_kek_commit_floor WHERE singleton_slot = 'org' AND kek_commit_floor_generation <= ?)";

const SELECT_OLD_KEK_ROWS_SQL: &str = "SELECT id, organization_id, key_purpose, algorithm, public_key, wrapped_seed, kek_id FROM ticket_signing_keys WHERE organization_id = ? AND kek_id = ? AND wrapped_seed IS NOT NULL ORDER BY id";

const FENCED_REWRAP_KEY_SQL: &str = "UPDATE ticket_signing_keys SET wrapped_seed = ?, kek_id = ?, updated_at = ? WHERE id = ? AND organization_id = ? AND kek_id = ? AND wrapped_seed IS NOT NULL AND EXISTS (SELECT 1 FROM org_kek_commit_floor WHERE singleton_slot = 'org' AND kek_commit_floor_generation <= ?)";

const COUNT_OLD_KEK_ROWS_SQL: &str = "SELECT COUNT(*) FROM ticket_signing_keys WHERE organization_id = ? AND kek_id = ? AND wrapped_seed IS NOT NULL";

/// Persisted org-store commit floor state.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrgFloorState {
    pub kek_commit_floor_generation: u32,
    pub needs_resweep: bool,
}

/// Receipt returned when creating and committing a fenced sealed ticket signing key.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FencedKeyCommitReceipt {
    pub kid: String,
    pub kek_id: KekId,
    pub kek_generation: u32,
    pub reservation: KekReservation,
    pub derived_public_key: Box<MlDsa65PublicKey>,
}

/// Receipt for one org store's barrier + re-wrap pass.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrgRewrapReceipt {
    pub organization_id: OrganizationId,
    pub floor_installed: u32,
    pub rewrapped_count: u64,
    pub old_rows_remaining: u64,
    pub needs_resweep: bool,
}

/// Witness for one inventoried org store (cold, empty, newly created, or restored).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrgStoreRotationWitness {
    pub organization_id: OrganizationId,
    pub floor_installed: u32,
    pub old_rows: u64,
    pub needs_resweep: bool,
}

/// Result of checking KEK rotation completion over an inventory of org stores.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RotationCompletionReport {
    pub target_generation: u32,
    pub ledger_floor: u32,
    pub complete: bool,
    pub incomplete_organizations: Vec<OrganizationId>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, thiserror::Error)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum OrgKekFenceError {
    #[error(
        "stale KEK writer: reservation generation {reservation_generation} is below org floor {org_floor_generation}"
    )]
    #[serde(rename_all = "camelCase")]
    StaleKekWriter {
        reservation_generation: u32,
        org_floor_generation: u32,
    },
    #[error("KEK ledger rejected reservation: {error}")]
    #[serde(rename_all = "camelCase")]
    Ledger { error: KekLedgerError },
    #[error("envelope custody check failed: {error}")]
    #[serde(rename_all = "camelCase")]
    Custody { error: EnvelopeCustodyError },
    #[error("org commit fence conflict while updating row")]
    CommitConflict,
    #[error("org store failure: {failure}")]
    #[serde(rename_all = "camelCase")]
    Store { failure: StoreFailure },
}

impl From<KekLedgerError> for OrgKekFenceError {
    fn from(error: KekLedgerError) -> Self {
        Self::Ledger { error }
    }
}

impl From<EnvelopeCustodyError> for OrgKekFenceError {
    fn from(error: EnvelopeCustodyError) -> Self {
        Self::Custody { error }
    }
}

impl From<StoreFailure> for OrgKekFenceError {
    fn from(failure: StoreFailure) -> Self {
        Self::Store { failure }
    }
}

/// Reads the org store's persisted KEK commit floor row, if initialized.
pub async fn read_org_floor_state<S: StatementStore>(
    org_store: &S,
) -> Result<Option<OrgFloorState>, OrgKekFenceError> {
    let outcome = org_store
        .read(Statement {
            sql: READ_ORG_FLOOR_SQL,
            args: Vec::new(),
        })
        .await?;
    let Some(row) = outcome.rows.first() else {
        return Ok(None);
    };
    Ok(Some(OrgFloorState {
        kek_commit_floor_generation: decode_u32_col(row.first(), "kek_commit_floor_generation")?,
        needs_resweep: decode_bool_col(row.get(1), "needs_resweep")?,
    }))
}

/// Runs on org-store creation and every open (Track 1 §4.6):
/// - Initializes the org floor from `ledger.write_floor()` on creation (`needs_resweep = false`).
/// - On subsequent opens, raises the floor monotonically if below `ledger.write_floor()` and
///   sets `needs_resweep = true` whenever the floor had to be raised (restored store).
pub async fn sync_org_floor_from_ledger<S, L, C, I>(
    org_store: &S,
    ledger: &L,
    clock: &C,
    ids: &I,
) -> Result<OrgFloorState, OrgKekFenceError>
where
    S: StatementStore,
    L: KekLedgerPort,
    C: Clock,
    I: IdSource,
{
    let ledger_floor = ledger.write_floor().await?;
    let now = format_rfc3339_millis(clock.now().unix_millis())?;
    let row_id = ids.new_id().hyphenated().to_string();
    let floor_sql = sql_u32(ledger_floor)?;
    let batch = StatementBatch {
        statements: vec![
            GuardedStatement {
                statement: Statement {
                    sql: ENSURE_ORG_FLOOR_SQL,
                    args: vec![
                        SqlValue::Text(row_id),
                        floor_sql.clone(),
                        SqlValue::Text(now.clone()),
                        SqlValue::Text(now.clone()),
                    ],
                },
                expect: RowExpectation::Any,
            },
            GuardedStatement {
                statement: Statement {
                    sql: SYNC_ORG_FLOOR_SQL,
                    args: vec![floor_sql.clone(), floor_sql, SqlValue::Text(now)],
                },
                expect: RowExpectation::Exactly(1),
            },
        ],
        alarm: AlarmUpdate::Unchanged,
    };
    match org_store.run_batch(batch).await? {
        BatchOutcome::Applied { .. } => {
            read_org_floor_state(org_store)
                .await?
                .ok_or(OrgKekFenceError::Store {
                    failure: StoreFailure::Unavailable,
                })
        }
        BatchOutcome::GuardFailed { .. }
        | BatchOutcome::ConstraintViolated { .. }
        | BatchOutcome::StatementRejected { .. } => Err(OrgKekFenceError::CommitConflict),
    }
}

/// Phase 3 barrier step (Track 1 §4.6): installs `kek_commit_floor_generation >= target`
/// in its own committed org-store transaction before any re-wrap sweep.
pub async fn install_org_commit_floor<S, C, I>(
    org_store: &S,
    target_generation: u32,
    clock: &C,
    ids: &I,
) -> Result<OrgFloorState, OrgKekFenceError>
where
    S: StatementStore,
    C: Clock,
    I: IdSource,
{
    let now = format_rfc3339_millis(clock.now().unix_millis())?;
    let row_id = ids.new_id().hyphenated().to_string();
    let target_sql = sql_u32(target_generation)?;
    let batch = StatementBatch {
        statements: vec![
            GuardedStatement {
                statement: Statement {
                    sql: ENSURE_ORG_FLOOR_SQL,
                    args: vec![
                        SqlValue::Text(row_id),
                        target_sql.clone(),
                        SqlValue::Text(now.clone()),
                        SqlValue::Text(now.clone()),
                    ],
                },
                expect: RowExpectation::Any,
            },
            GuardedStatement {
                statement: Statement {
                    sql: INSTALL_ORG_FLOOR_SQL,
                    args: vec![target_sql, SqlValue::Text(now)],
                },
                expect: RowExpectation::Exactly(1),
            },
        ],
        alarm: AlarmUpdate::Unchanged,
    };
    match org_store.run_batch(batch).await? {
        BatchOutcome::Applied { .. } => {
            read_org_floor_state(org_store)
                .await?
                .ok_or(OrgKekFenceError::Store {
                    failure: StoreFailure::Unavailable,
                })
        }
        BatchOutcome::GuardFailed { .. }
        | BatchOutcome::ConstraintViolated { .. }
        | BatchOutcome::StatementRejected { .. } => Err(OrgKekFenceError::CommitConflict),
    }
}

/// Commits an already-reserved, already-sealed ticket signing key row subject
/// to the org-store KEK commit fence (`kek_commit_floor_generation <= reservation.generation`).
pub(crate) fn fenced_insert_ticket_key_statement(
    organization_id: &OrganizationId,
    kid: &str,
    sealed: &SealedSigningSeed,
    reservation: &KekReservation,
    now_ms: i64,
    now_rfc3339: &str,
) -> Result<GuardedStatement, OrgKekFenceError> {
    if sealed.kek_generation() != reservation.generation {
        return Err(OrgKekFenceError::StaleKekWriter {
            reservation_generation: reservation.generation,
            org_floor_generation: sealed.kek_generation(),
        });
    }
    Ok(GuardedStatement {
        statement: Statement {
            sql: FENCED_INSERT_KEY_SQL,
            args: vec![
                SqlValue::Text(kid.to_owned()),
                SqlValue::Text(organization_id.as_str().to_owned()),
                SqlValue::Text(TICKET_KEY_PURPOSE.to_owned()),
                SqlValue::Text(TICKET_KEY_ALGORITHM.to_owned()),
                SqlValue::Blob(sealed.derived_public_key().to_vec()),
                SqlValue::Blob(sealed.envelope_bytes().to_vec()),
                SqlValue::Text(sealed.kek_id().as_str().to_owned()),
                sql_i64(now_ms, "staged_at_ms")?,
                SqlValue::Text(now_rfc3339.to_owned()),
                SqlValue::Text(now_rfc3339.to_owned()),
                sql_u32(reservation.generation)?,
            ],
        },
        expect: RowExpectation::Exactly(1),
    })
}

/// Creates, reserves on `KekLedger`, seals under the write KEK, and commits a
/// new ticket signing key row fenced by `org_kek_commit_floor`.
#[expect(
    clippy::too_many_arguments,
    reason = "explicit runtime ports keep core independent of host globals"
)]
pub async fn create_and_commit_fenced_signing_key<St, L, Sig, W, C, I>(
    org_store: &St,
    ledger: &L,
    signing: &Sig,
    key_wrap: &W,
    keks: &KekDocument,
    organization_id: &OrganizationId,
    clock: &C,
    ids: &I,
) -> Result<FencedKeyCommitReceipt, OrgKekFenceError>
where
    St: StatementStore,
    L: KekLedgerPort,
    Sig: MlDsa65Signing,
    W: Aes256GcmKeyWrap,
    C: Clock,
    I: IdSource,
{
    create_and_commit_fenced_signing_key_inner(
        org_store,
        ledger,
        signing,
        key_wrap,
        keks,
        organization_id,
        clock,
        ids,
        async {},
    )
    .await
}

/// Test-only variant with a pause hook fired after the ledger reservation and
/// seal have completed, immediately before the org-store fenced commit (F5).
#[cfg(feature = "test-support")]
#[expect(
    clippy::too_many_arguments,
    reason = "shares all runtime ports plus the test-only pause hook"
)]
pub async fn create_and_commit_fenced_signing_key_with_hook<St, L, Sig, W, C, I, Hook>(
    org_store: &St,
    ledger: &L,
    signing: &Sig,
    key_wrap: &W,
    keks: &KekDocument,
    organization_id: &OrganizationId,
    clock: &C,
    ids: &I,
    before_org_commit: Hook,
) -> Result<FencedKeyCommitReceipt, OrgKekFenceError>
where
    St: StatementStore,
    L: KekLedgerPort,
    Sig: MlDsa65Signing,
    W: Aes256GcmKeyWrap,
    C: Clock,
    I: IdSource,
    Hook: Future<Output = ()> + Send,
{
    create_and_commit_fenced_signing_key_inner(
        org_store,
        ledger,
        signing,
        key_wrap,
        keks,
        organization_id,
        clock,
        ids,
        before_org_commit,
    )
    .await
}

#[expect(
    clippy::too_many_arguments,
    reason = "internal helper taking explicit runtime ports without hidden globals"
)]
async fn create_and_commit_fenced_signing_key_inner<St, L, Sig, W, C, I, Hook>(
    org_store: &St,
    ledger: &L,
    signing: &Sig,
    key_wrap: &W,
    keks: &KekDocument,
    organization_id: &OrganizationId,
    clock: &C,
    ids: &I,
    before_org_commit: Hook,
) -> Result<FencedKeyCommitReceipt, OrgKekFenceError>
where
    St: StatementStore,
    L: KekLedgerPort,
    Sig: MlDsa65Signing,
    W: Aes256GcmKeyWrap,
    C: Clock,
    I: IdSource,
    Hook: Future<Output = ()> + Send,
{
    let reservation = ledger.reserve(keks.write_generation()).await?;
    let seed = signing
        .generate_ml_dsa_65_seed()
        .map_err(|_| EnvelopeCustodyError::CryptoFailure)?;
    let kid = ids.new_id().hyphenated().to_string();
    let sealed = seal_signing_seed(signing, key_wrap, keks, organization_id, &kid, &seed).await?;
    drop(seed);

    before_org_commit.await;

    let now_ms = clock.now().unix_millis();
    let now_rfc3339 = format_rfc3339_millis(now_ms)?;
    let stmt = fenced_insert_ticket_key_statement(
        organization_id,
        &kid,
        &sealed,
        &reservation,
        now_ms,
        &now_rfc3339,
    )?;
    let batch = StatementBatch {
        statements: vec![stmt],
        alarm: AlarmUpdate::Unchanged,
    };

    match org_store.run_batch(batch).await? {
        BatchOutcome::Applied { .. } => Ok(FencedKeyCommitReceipt {
            kid,
            kek_id: sealed.kek_id().clone(),
            kek_generation: sealed.kek_generation(),
            reservation,
            derived_public_key: Box::new(*sealed.derived_public_key()),
        }),
        BatchOutcome::GuardFailed { .. } => {
            let floor = read_org_floor_state(org_store)
                .await?
                .map_or(0, |s| s.kek_commit_floor_generation);
            if floor > reservation.generation {
                Err(OrgKekFenceError::StaleKekWriter {
                    reservation_generation: reservation.generation,
                    org_floor_generation: floor,
                })
            } else {
                Err(OrgKekFenceError::CommitConflict)
            }
        }
        BatchOutcome::ConstraintViolated { .. } | BatchOutcome::StatementRejected { .. } => {
            Err(OrgKekFenceError::CommitConflict)
        }
    }
}

/// Phase 3 sweep step (Track 1 §4.6): re-wraps every row in `ticket_signing_keys`
/// currently sealed under `old_kek_id` to `keks.write_kek()`. Each re-wrap
/// reserves a fresh slot on `KekLedger` before encrypting and commits under the
/// org-store commit fence. Clears `needs_resweep` once `old_rows == 0` and
/// `floor_installed >= write_generation`.
#[expect(
    clippy::too_many_arguments,
    reason = "explicit runtime ports keep core free of host globals"
)]
pub async fn rewrap_org_signing_keys<St, L, Sig, W, C>(
    org_store: &St,
    ledger: &L,
    signing: &Sig,
    key_wrap: &W,
    keks: &KekDocument,
    organization_id: &OrganizationId,
    old_kek_id: &KekId,
    clock: &C,
) -> Result<OrgRewrapReceipt, OrgKekFenceError>
where
    St: StatementStore,
    L: KekLedgerPort,
    Sig: MlDsa65Signing,
    W: Aes256GcmKeyWrap,
    C: Clock,
{
    rewrap_org_signing_keys_inner(
        org_store,
        ledger,
        signing,
        key_wrap,
        keks,
        organization_id,
        old_kek_id,
        clock,
        async {},
    )
    .await
}

/// Test-only re-wrap variant with a pause hook between reservation+seal and org commit.
#[cfg(feature = "test-support")]
#[expect(
    clippy::too_many_arguments,
    reason = "explicit runtime ports plus test-only pause hook"
)]
pub async fn rewrap_org_signing_keys_with_hook<St, L, Sig, W, C, Hook>(
    org_store: &St,
    ledger: &L,
    signing: &Sig,
    key_wrap: &W,
    keks: &KekDocument,
    organization_id: &OrganizationId,
    old_kek_id: &KekId,
    clock: &C,
    before_org_commit: Hook,
) -> Result<OrgRewrapReceipt, OrgKekFenceError>
where
    St: StatementStore,
    L: KekLedgerPort,
    Sig: MlDsa65Signing,
    W: Aes256GcmKeyWrap,
    C: Clock,
    Hook: Future<Output = ()> + Send,
{
    rewrap_org_signing_keys_inner(
        org_store,
        ledger,
        signing,
        key_wrap,
        keks,
        organization_id,
        old_kek_id,
        clock,
        before_org_commit,
    )
    .await
}

#[expect(
    clippy::too_many_arguments,
    reason = "internal helper taking explicit runtime ports"
)]
async fn rewrap_org_signing_keys_inner<St, L, Sig, W, C, Hook>(
    org_store: &St,
    ledger: &L,
    signing: &Sig,
    key_wrap: &W,
    keks: &KekDocument,
    organization_id: &OrganizationId,
    old_kek_id: &KekId,
    clock: &C,
    before_org_commit: Hook,
) -> Result<OrgRewrapReceipt, OrgKekFenceError>
where
    St: StatementStore,
    L: KekLedgerPort,
    Sig: MlDsa65Signing,
    W: Aes256GcmKeyWrap,
    C: Clock,
    Hook: Future<Output = ()> + Send,
{
    let rows = org_store
        .read(Statement {
            sql: SELECT_OLD_KEK_ROWS_SQL,
            args: vec![
                SqlValue::Text(organization_id.as_str().to_owned()),
                SqlValue::Text(old_kek_id.as_str().to_owned()),
            ],
        })
        .await?;

    let mut before_hook = Some(before_org_commit);
    let mut rewrapped_count = 0u64;

    for row in &rows.rows {
        let kid = decode_text_col(row.first(), "id")?;
        let row_org = decode_text_col(row.get(1), "organization_id")?;
        let key_purpose = decode_text_col(row.get(2), "key_purpose")?;
        let algorithm = decode_text_col(row.get(3), "algorithm")?;
        let public_key = crate::kek_ledger::decode_blob_col(row.get(4), "public_key")?;
        let wrapped_seed = crate::kek_ledger::decode_blob_col(row.get(5), "wrapped_seed")?;
        let kek_id = decode_text_col(row.get(6), "kek_id")?;

        let stored_row = StoredTicketKeyRow {
            kid: &kid,
            organization_id: &row_org,
            key_purpose: &key_purpose,
            algorithm: &algorithm,
            public_key: &public_key,
            wrapped_seed: &wrapped_seed,
            kek_id: &kek_id,
        };
        let mut noop = |_stage: UnwrapBoundaryStage| {};
        let (_validated, seed) = unwrap_and_derive_with_seed(
            signing,
            key_wrap,
            keks,
            organization_id,
            &stored_row,
            &mut noop,
        )
        .await?;

        let reservation = ledger.reserve(keks.write_generation()).await?;
        let sealed =
            seal_signing_seed(signing, key_wrap, keks, organization_id, &kid, &seed).await?;
        drop(seed);

        if let Some(hook) = before_hook.take() {
            hook.await;
        }

        let now = format_rfc3339_millis(clock.now().unix_millis())?;
        let batch = StatementBatch {
            statements: vec![GuardedStatement {
                statement: Statement {
                    sql: FENCED_REWRAP_KEY_SQL,
                    args: vec![
                        SqlValue::Blob(sealed.envelope_bytes().to_vec()),
                        SqlValue::Text(sealed.kek_id().as_str().to_owned()),
                        SqlValue::Text(now),
                        SqlValue::Text(kid),
                        SqlValue::Text(organization_id.as_str().to_owned()),
                        SqlValue::Text(old_kek_id.as_str().to_owned()),
                        sql_u32(reservation.generation)?,
                    ],
                },
                expect: RowExpectation::Exactly(1),
            }],
            alarm: AlarmUpdate::Unchanged,
        };
        match org_store.run_batch(batch).await? {
            BatchOutcome::Applied { .. } => {
                rewrapped_count = rewrapped_count.saturating_add(1);
            }
            BatchOutcome::GuardFailed { .. } => {
                let floor = read_org_floor_state(org_store)
                    .await?
                    .map_or(0, |s| s.kek_commit_floor_generation);
                if floor > reservation.generation {
                    return Err(OrgKekFenceError::StaleKekWriter {
                        reservation_generation: reservation.generation,
                        org_floor_generation: floor,
                    });
                }
                return Err(OrgKekFenceError::CommitConflict);
            }
            BatchOutcome::ConstraintViolated { .. } | BatchOutcome::StatementRejected { .. } => {
                return Err(OrgKekFenceError::CommitConflict);
            }
        }
    }

    let old_rows_remaining = count_old_kek_rows(org_store, organization_id, old_kek_id).await?;
    let mut floor = read_org_floor_state(org_store)
        .await?
        .unwrap_or(OrgFloorState {
            kek_commit_floor_generation: 0,
            needs_resweep: false,
        });

    if old_rows_remaining == 0
        && floor.needs_resweep
        && floor.kek_commit_floor_generation >= keks.write_generation()
    {
        let now = format_rfc3339_millis(clock.now().unix_millis())?;
        let clear = StatementBatch {
            statements: vec![GuardedStatement {
                statement: Statement {
                    sql: CLEAR_NEEDS_RESWEEP_SQL,
                    args: vec![SqlValue::Text(now), sql_u32(keks.write_generation())?],
                },
                expect: RowExpectation::Exactly(1),
            }],
            alarm: AlarmUpdate::Unchanged,
        };
        if matches!(
            org_store.run_batch(clear).await?,
            BatchOutcome::Applied { .. }
        ) {
            floor.needs_resweep = false;
        }
    }

    Ok(OrgRewrapReceipt {
        organization_id: organization_id.clone(),
        floor_installed: floor.kek_commit_floor_generation,
        rewrapped_count,
        old_rows_remaining,
        needs_resweep: floor.needs_resweep,
    })
}

/// Counts persisted ticket signing keys in `org_store` still wrapped under `old_kek_id`.
pub async fn count_old_kek_rows<S: StatementStore>(
    org_store: &S,
    organization_id: &OrganizationId,
    old_kek_id: &KekId,
) -> Result<u64, OrgKekFenceError> {
    let outcome = org_store
        .read(Statement {
            sql: COUNT_OLD_KEK_ROWS_SQL,
            args: vec![
                SqlValue::Text(organization_id.as_str().to_owned()),
                SqlValue::Text(old_kek_id.as_str().to_owned()),
            ],
        })
        .await?;
    let Some(row) = outcome.rows.first() else {
        return Ok(0);
    };
    Ok(decode_u64_col(row.first(), "old_rows")?)
}

/// Inspects an org store to build its Phase 4 completion witness.
pub async fn inspect_org_rotation_witness<S: StatementStore>(
    org_store: &S,
    organization_id: &OrganizationId,
    old_kek_id: &KekId,
) -> Result<OrgStoreRotationWitness, OrgKekFenceError> {
    let floor = read_org_floor_state(org_store)
        .await?
        .unwrap_or(OrgFloorState {
            kek_commit_floor_generation: 0,
            needs_resweep: false,
        });
    let old_rows = count_old_kek_rows(org_store, organization_id, old_kek_id).await?;
    Ok(OrgStoreRotationWitness {
        organization_id: organization_id.clone(),
        floor_installed: floor.kek_commit_floor_generation,
        old_rows,
        needs_resweep: floor.needs_resweep,
    })
}

/// Phase 4 completion check across an inventory of org stores (including cold,
/// empty, newly created, and restored stores).
#[must_use]
pub fn check_rotation_completion(
    ledger_floor: u32,
    target_generation: u32,
    witnesses: &[OrgStoreRotationWitness],
) -> RotationCompletionReport {
    let mut incomplete = Vec::new();
    for witness in witnesses {
        if witness.floor_installed < target_generation
            || witness.old_rows > 0
            || witness.needs_resweep
        {
            incomplete.push(witness.organization_id.clone());
        }
    }
    let complete = ledger_floor >= target_generation && incomplete.is_empty();
    RotationCompletionReport {
        target_generation,
        ledger_floor,
        complete,
        incomplete_organizations: incomplete,
    }
}

#[cfg(test)]
#[path = "org_kek_fence_test.rs"]
mod tests;
