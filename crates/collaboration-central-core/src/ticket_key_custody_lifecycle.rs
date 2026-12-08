//! Atomic ticket signing-key lifecycle transitions (`stage`, `activate`,
//! `grace`, `retire`, `revoke`) paired with `central_revocation_log` appends.

use crate::kek_ledger::{KekLedgerPort, StatementStore, format_rfc3339_millis};
use crate::org_kek_fence::{fenced_insert_ticket_key_statement, read_org_floor_state};
use crate::ticket_key_custody_sql::{
    UPDATE_ACTIVATE_STAGED_SQL, UPDATE_GRACE_ACTIVE_SQL, UPDATE_RETIRE_KEY_SQL,
    UPDATE_REVOKE_KEY_SQL, append_revocation_log_statement, read_active_key_id, read_key_meta,
    read_latest_revocation_seq, sql_i64_checked,
};
use crate::ticket_key_custody_types::{
    CentralRevocationEvent, KeyLifecycleTransitionReceipt, STAGE_INTERVAL_MS, StagedKeyReceipt,
    TICKET_SKEW_MS, TicketKeyCustodyError, TicketKeyLifecycle, TicketKeyOwnerCache,
};
use crate::ticket_key_envelope::{
    EnvelopeCustodyError, KekDocument, TICKET_KEY_PURPOSE, seal_signing_seed,
};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use central_storage::{
    AlarmUpdate, BatchOutcome, GuardedStatement, RowExpectation, SqlValue, Statement,
    StatementBatch,
};
use fleet_identity_protocol::OrganizationId;
use fleet_runtime_ports::{
    Aes256GcmKeyWrap, Clock, IdSource, MlDsa65Seed, MlDsa65Signing, MlDsa65SigningKey,
};

#[expect(
    clippy::too_many_arguments,
    reason = "explicit runtime ports avoid global state across Tokio and Cloudflare"
)]
pub async fn stage_ticket_signing_key<St, L, Sig, W, C, I>(
    org_store: &St,
    ledger: &L,
    signing: &Sig,
    key_wrap: &W,
    keks: &KekDocument,
    organization_id: &OrganizationId,
    clock: &C,
    ids: &I,
) -> Result<StagedKeyReceipt, TicketKeyCustodyError>
where
    St: StatementStore,
    L: KekLedgerPort,
    Sig: MlDsa65Signing,
    W: Aes256GcmKeyWrap,
    C: Clock,
    I: IdSource,
{
    stage_ticket_signing_key_inner(
        org_store,
        ledger,
        signing,
        key_wrap,
        keks,
        organization_id,
        clock,
        ids,
        None,
        false,
    )
    .await
}

#[cfg(feature = "test-support")]
#[expect(
    clippy::too_many_arguments,
    reason = "explicit runtime ports plus F8 fault flag"
)]
pub async fn stage_ticket_signing_key_with_fault<St, L, Sig, W, C, I>(
    org_store: &St,
    ledger: &L,
    signing: &Sig,
    key_wrap: &W,
    keks: &KekDocument,
    organization_id: &OrganizationId,
    clock: &C,
    ids: &I,
    inject_log_append_fault: bool,
) -> Result<StagedKeyReceipt, TicketKeyCustodyError>
where
    St: StatementStore,
    L: KekLedgerPort,
    Sig: MlDsa65Signing,
    W: Aes256GcmKeyWrap,
    C: Clock,
    I: IdSource,
{
    stage_ticket_signing_key_inner(
        org_store,
        ledger,
        signing,
        key_wrap,
        keks,
        organization_id,
        clock,
        ids,
        None,
        inject_log_append_fault,
    )
    .await
}

#[cfg(feature = "test-support")]
#[expect(
    clippy::too_many_arguments,
    reason = "explicit runtime ports plus deterministic V5 scan seed"
)]
pub async fn stage_ticket_signing_key_with_seed<St, L, Sig, W, C, I>(
    org_store: &St,
    ledger: &L,
    signing: &Sig,
    key_wrap: &W,
    keks: &KekDocument,
    organization_id: &OrganizationId,
    clock: &C,
    ids: &I,
    seed: MlDsa65Seed,
) -> Result<StagedKeyReceipt, TicketKeyCustodyError>
where
    St: StatementStore,
    L: KekLedgerPort,
    Sig: MlDsa65Signing,
    W: Aes256GcmKeyWrap,
    C: Clock,
    I: IdSource,
{
    stage_ticket_signing_key_inner(
        org_store,
        ledger,
        signing,
        key_wrap,
        keks,
        organization_id,
        clock,
        ids,
        Some(seed),
        false,
    )
    .await
}

#[expect(
    clippy::too_many_arguments,
    reason = "internal helper taking explicit runtime ports"
)]
async fn stage_ticket_signing_key_inner<St, L, Sig, W, C, I>(
    org_store: &St,
    ledger: &L,
    signing: &Sig,
    key_wrap: &W,
    keks: &KekDocument,
    organization_id: &OrganizationId,
    clock: &C,
    ids: &I,
    provided_seed: Option<MlDsa65Seed>,
    inject_log_append_fault: bool,
) -> Result<StagedKeyReceipt, TicketKeyCustodyError>
where
    St: StatementStore,
    L: KekLedgerPort,
    Sig: MlDsa65Signing,
    W: Aes256GcmKeyWrap,
    C: Clock,
    I: IdSource,
{
    let reservation = ledger.reserve(keks.write_generation()).await?;
    let seed = match provided_seed {
        Some(seed) => seed,
        None => signing
            .generate_ml_dsa_65_seed()
            .map_err(|_| TicketKeyCustodyError::Custody {
                kid: String::new(),
                error: EnvelopeCustodyError::CryptoFailure,
            })?,
    };
    let kid = ids.new_id().hyphenated().to_string();
    let sealed = seal_signing_seed(signing, key_wrap, keks, organization_id, &kid, &seed)
        .await
        .map_err(|error| TicketKeyCustodyError::Custody {
            kid: kid.clone(),
            error,
        })?;
    drop(seed);

    let now_ms = clock.now().unix_millis();
    let now_rfc3339 = format_rfc3339_millis(now_ms)?;
    let insert_key = fenced_insert_ticket_key_statement(
        organization_id,
        &kid,
        &sealed,
        &reservation,
        now_ms,
        &now_rfc3339,
    )?;
    let event = CentralRevocationEvent::TicketKeyStaged {
        kid: kid.clone(),
        public_key_b64url: URL_SAFE_NO_PAD.encode(sealed.derived_public_key()),
    };
    let event_id = ids.new_id().hyphenated().to_string();
    let insert_log =
        append_revocation_log_statement(&event_id, &event, &now_rfc3339, inject_log_append_fault)?;

    let batch = StatementBatch {
        statements: vec![insert_key, insert_log],
        alarm: AlarmUpdate::Unchanged,
    };
    match org_store.run_batch(batch).await? {
        BatchOutcome::Applied { .. } => {
            let log_seq = read_latest_revocation_seq(org_store).await?;
            Ok(StagedKeyReceipt {
                kid,
                kek_id: sealed.kek_id().clone(),
                derived_public_key: Box::new(*sealed.derived_public_key()),
                log_seq,
            })
        }
        BatchOutcome::GuardFailed { index: 0, .. } => {
            let floor = read_org_floor_state(org_store)
                .await?
                .map_or(0, |s| s.kek_commit_floor_generation);
            if floor > reservation.generation {
                Err(TicketKeyCustodyError::StaleKekWriter {
                    reservation_generation: reservation.generation,
                    org_floor_generation: floor,
                })
            } else {
                Err(TicketKeyCustodyError::TransactionRolledBack)
            }
        }
        BatchOutcome::GuardFailed { .. }
        | BatchOutcome::ConstraintViolated { .. }
        | BatchOutcome::StatementRejected { .. } => {
            Err(TicketKeyCustodyError::TransactionRolledBack)
        }
    }
}

pub async fn activate_ticket_signing_key<St, C, I>(
    org_store: &St,
    organization_id: &OrganizationId,
    kid: &str,
    clock: &C,
    ids: &I,
) -> Result<KeyLifecycleTransitionReceipt, TicketKeyCustodyError>
where
    St: StatementStore,
    C: Clock,
    I: IdSource,
{
    activate_ticket_signing_key_inner(org_store, organization_id, kid, clock, ids, false).await
}

#[cfg(feature = "test-support")]
pub async fn activate_ticket_signing_key_with_fault<St, C, I>(
    org_store: &St,
    organization_id: &OrganizationId,
    kid: &str,
    clock: &C,
    ids: &I,
    inject_log_append_fault: bool,
) -> Result<KeyLifecycleTransitionReceipt, TicketKeyCustodyError>
where
    St: StatementStore,
    C: Clock,
    I: IdSource,
{
    activate_ticket_signing_key_inner(
        org_store,
        organization_id,
        kid,
        clock,
        ids,
        inject_log_append_fault,
    )
    .await
}

async fn activate_ticket_signing_key_inner<St, C, I>(
    org_store: &St,
    organization_id: &OrganizationId,
    kid: &str,
    clock: &C,
    ids: &I,
    inject_log_append_fault: bool,
) -> Result<KeyLifecycleTransitionReceipt, TicketKeyCustodyError>
where
    St: StatementStore,
    C: Clock,
    I: IdSource,
{
    let meta = read_key_meta(org_store, organization_id, kid)
        .await?
        .ok_or_else(|| TicketKeyCustodyError::KeyNotFound {
            kid: kid.to_owned(),
        })?;
    if meta.lifecycle != TicketKeyLifecycle::Staged {
        return Err(TicketKeyCustodyError::InvalidLifecycleTransition {
            kid: kid.to_owned(),
            lifecycle: meta.lifecycle,
        });
    }
    let now_ms = clock.now().unix_millis();
    let earliest = meta.staged_at_ms.saturating_add(STAGE_INTERVAL_MS);
    if now_ms < earliest {
        return Err(TicketKeyCustodyError::StageIntervalNotElapsed {
            kid: kid.to_owned(),
            now_ms,
            earliest_activate_at_ms: earliest,
        });
    }
    let now_rfc3339 = format_rfc3339_millis(now_ms)?;
    let previous_active =
        read_active_key_id(org_store, organization_id, TICKET_KEY_PURPOSE).await?;

    let mut statements = Vec::with_capacity(4);
    if let Some(ref prev_kid) = previous_active {
        statements.push(GuardedStatement {
            statement: Statement {
                sql: UPDATE_GRACE_ACTIVE_SQL,
                args: vec![
                    sql_i64_checked(now_ms, "graced_at_ms")?,
                    SqlValue::Text(now_rfc3339.clone()),
                    SqlValue::Text(prev_kid.clone()),
                    SqlValue::Text(organization_id.as_str().to_owned()),
                    SqlValue::Text(TICKET_KEY_PURPOSE.to_owned()),
                ],
            },
            expect: RowExpectation::Exactly(1),
        });
        let grace_event_id = ids.new_id().hyphenated().to_string();
        statements.push(append_revocation_log_statement(
            &grace_event_id,
            &CentralRevocationEvent::TicketKeyGraced {
                kid: prev_kid.clone(),
            },
            &now_rfc3339,
            false,
        )?);
    }

    statements.push(GuardedStatement {
        statement: Statement {
            sql: UPDATE_ACTIVATE_STAGED_SQL,
            args: vec![
                sql_i64_checked(now_ms, "activated_at_ms")?,
                SqlValue::Text(now_rfc3339.clone()),
                SqlValue::Text(kid.to_owned()),
                SqlValue::Text(organization_id.as_str().to_owned()),
                SqlValue::Text(TICKET_KEY_PURPOSE.to_owned()),
                sql_i64_checked(now_ms, "now_ms")?,
                sql_i64_checked(STAGE_INTERVAL_MS, "stage_interval_ms")?,
                SqlValue::Text(organization_id.as_str().to_owned()),
                SqlValue::Text(TICKET_KEY_PURPOSE.to_owned()),
            ],
        },
        expect: RowExpectation::Exactly(1),
    });
    let act_event_id = ids.new_id().hyphenated().to_string();
    statements.push(append_revocation_log_statement(
        &act_event_id,
        &CentralRevocationEvent::TicketKeyActivated {
            kid: kid.to_owned(),
        },
        &now_rfc3339,
        inject_log_append_fault,
    )?);

    let batch = StatementBatch {
        statements,
        alarm: AlarmUpdate::Unchanged,
    };
    match org_store.run_batch(batch).await? {
        BatchOutcome::Applied { .. } => {
            let log_seq = read_latest_revocation_seq(org_store).await?;
            Ok(KeyLifecycleTransitionReceipt {
                kid: kid.to_owned(),
                lifecycle: TicketKeyLifecycle::Active,
                lifecycle_generation: meta.lifecycle_generation + 1,
                graced_previous_kid: previous_active,
                log_seq,
            })
        }
        BatchOutcome::GuardFailed { .. }
        | BatchOutcome::ConstraintViolated { .. }
        | BatchOutcome::StatementRejected { .. } => {
            Err(TicketKeyCustodyError::TransactionRolledBack)
        }
    }
}

pub async fn grace_ticket_signing_key<St, C, I>(
    org_store: &St,
    organization_id: &OrganizationId,
    kid: &str,
    clock: &C,
    ids: &I,
) -> Result<KeyLifecycleTransitionReceipt, TicketKeyCustodyError>
where
    St: StatementStore,
    C: Clock,
    I: IdSource,
{
    let meta = read_key_meta(org_store, organization_id, kid)
        .await?
        .ok_or_else(|| TicketKeyCustodyError::KeyNotFound {
            kid: kid.to_owned(),
        })?;
    if meta.lifecycle != TicketKeyLifecycle::Active {
        return Err(TicketKeyCustodyError::InvalidLifecycleTransition {
            kid: kid.to_owned(),
            lifecycle: meta.lifecycle,
        });
    }
    let now_ms = clock.now().unix_millis();
    let now_rfc3339 = format_rfc3339_millis(now_ms)?;
    let event_id = ids.new_id().hyphenated().to_string();
    let batch = StatementBatch {
        statements: vec![
            GuardedStatement {
                statement: Statement {
                    sql: UPDATE_GRACE_ACTIVE_SQL,
                    args: vec![
                        sql_i64_checked(now_ms, "graced_at_ms")?,
                        SqlValue::Text(now_rfc3339.clone()),
                        SqlValue::Text(kid.to_owned()),
                        SqlValue::Text(organization_id.as_str().to_owned()),
                        SqlValue::Text(TICKET_KEY_PURPOSE.to_owned()),
                    ],
                },
                expect: RowExpectation::Exactly(1),
            },
            append_revocation_log_statement(
                &event_id,
                &CentralRevocationEvent::TicketKeyGraced {
                    kid: kid.to_owned(),
                },
                &now_rfc3339,
                false,
            )?,
        ],
        alarm: AlarmUpdate::Unchanged,
    };
    match org_store.run_batch(batch).await? {
        BatchOutcome::Applied { .. } => {
            let log_seq = read_latest_revocation_seq(org_store).await?;
            Ok(KeyLifecycleTransitionReceipt {
                kid: kid.to_owned(),
                lifecycle: TicketKeyLifecycle::Grace,
                lifecycle_generation: meta.lifecycle_generation + 1,
                graced_previous_kid: None,
                log_seq,
            })
        }
        BatchOutcome::GuardFailed { .. }
        | BatchOutcome::ConstraintViolated { .. }
        | BatchOutcome::StatementRejected { .. } => {
            Err(TicketKeyCustodyError::TransactionRolledBack)
        }
    }
}

pub async fn retire_ticket_signing_key<St, K, C, I>(
    org_store: &St,
    cache: Option<&TicketKeyOwnerCache<K>>,
    organization_id: &OrganizationId,
    kid: &str,
    clock: &C,
    ids: &I,
) -> Result<KeyLifecycleTransitionReceipt, TicketKeyCustodyError>
where
    St: StatementStore,
    K: MlDsa65SigningKey,
    C: Clock,
    I: IdSource,
{
    retire_ticket_signing_key_inner(org_store, cache, organization_id, kid, clock, ids, false).await
}

#[cfg(feature = "test-support")]
pub async fn retire_ticket_signing_key_with_fault<St, K, C, I>(
    org_store: &St,
    cache: Option<&TicketKeyOwnerCache<K>>,
    organization_id: &OrganizationId,
    kid: &str,
    clock: &C,
    ids: &I,
    inject_log_append_fault: bool,
) -> Result<KeyLifecycleTransitionReceipt, TicketKeyCustodyError>
where
    St: StatementStore,
    K: MlDsa65SigningKey,
    C: Clock,
    I: IdSource,
{
    retire_ticket_signing_key_inner(
        org_store,
        cache,
        organization_id,
        kid,
        clock,
        ids,
        inject_log_append_fault,
    )
    .await
}

async fn retire_ticket_signing_key_inner<St, K, C, I>(
    org_store: &St,
    cache: Option<&TicketKeyOwnerCache<K>>,
    organization_id: &OrganizationId,
    kid: &str,
    clock: &C,
    ids: &I,
    inject_log_append_fault: bool,
) -> Result<KeyLifecycleTransitionReceipt, TicketKeyCustodyError>
where
    St: StatementStore,
    K: MlDsa65SigningKey,
    C: Clock,
    I: IdSource,
{
    let meta = read_key_meta(org_store, organization_id, kid)
        .await?
        .ok_or_else(|| TicketKeyCustodyError::KeyNotFound {
            kid: kid.to_owned(),
        })?;
    if matches!(
        meta.lifecycle,
        TicketKeyLifecycle::Retired | TicketKeyLifecycle::Revoked
    ) {
        return Err(TicketKeyCustodyError::InvalidLifecycleTransition {
            kid: kid.to_owned(),
            lifecycle: meta.lifecycle,
        });
    }
    let now_ms = clock.now().unix_millis();
    if let Some(watermark) = meta.last_issued_expires_at_ms {
        let cutoff = watermark.saturating_add(TICKET_SKEW_MS);
        if now_ms <= cutoff {
            return Err(TicketKeyCustodyError::RetireWindowNotElapsed {
                kid: kid.to_owned(),
                now_ms,
                cutoff_ms: cutoff,
            });
        }
    }
    let now_rfc3339 = format_rfc3339_millis(now_ms)?;
    let event_id = ids.new_id().hyphenated().to_string();
    let batch = StatementBatch {
        statements: vec![
            GuardedStatement {
                statement: Statement {
                    sql: UPDATE_RETIRE_KEY_SQL,
                    args: vec![
                        sql_i64_checked(now_ms, "retired_at_ms")?,
                        SqlValue::Text(now_rfc3339.clone()),
                        SqlValue::Text(kid.to_owned()),
                        SqlValue::Text(organization_id.as_str().to_owned()),
                        sql_i64_checked(now_ms, "now_ms")?,
                        sql_i64_checked(TICKET_SKEW_MS, "ticket_skew_ms")?,
                    ],
                },
                expect: RowExpectation::Exactly(1),
            },
            append_revocation_log_statement(
                &event_id,
                &CentralRevocationEvent::TicketKeyRetired {
                    kid: kid.to_owned(),
                },
                &now_rfc3339,
                inject_log_append_fault,
            )?,
        ],
        alarm: AlarmUpdate::Unchanged,
    };
    match org_store.run_batch(batch).await? {
        BatchOutcome::Applied { .. } => {
            if let Some(cache) = cache {
                cache.evict(kid);
            }
            let log_seq = read_latest_revocation_seq(org_store).await?;
            Ok(KeyLifecycleTransitionReceipt {
                kid: kid.to_owned(),
                lifecycle: TicketKeyLifecycle::Retired,
                lifecycle_generation: meta.lifecycle_generation + 1,
                graced_previous_kid: None,
                log_seq,
            })
        }
        BatchOutcome::GuardFailed { .. }
        | BatchOutcome::ConstraintViolated { .. }
        | BatchOutcome::StatementRejected { .. } => {
            Err(TicketKeyCustodyError::TransactionRolledBack)
        }
    }
}

pub async fn revoke_ticket_signing_key<St, K, C, I>(
    org_store: &St,
    cache: Option<&TicketKeyOwnerCache<K>>,
    organization_id: &OrganizationId,
    kid: &str,
    clock: &C,
    ids: &I,
) -> Result<KeyLifecycleTransitionReceipt, TicketKeyCustodyError>
where
    St: StatementStore,
    K: MlDsa65SigningKey,
    C: Clock,
    I: IdSource,
{
    revoke_ticket_signing_key_inner(org_store, cache, organization_id, kid, clock, ids, false).await
}

#[cfg(feature = "test-support")]
pub async fn revoke_ticket_signing_key_with_fault<St, K, C, I>(
    org_store: &St,
    cache: Option<&TicketKeyOwnerCache<K>>,
    organization_id: &OrganizationId,
    kid: &str,
    clock: &C,
    ids: &I,
    inject_log_append_fault: bool,
) -> Result<KeyLifecycleTransitionReceipt, TicketKeyCustodyError>
where
    St: StatementStore,
    K: MlDsa65SigningKey,
    C: Clock,
    I: IdSource,
{
    revoke_ticket_signing_key_inner(
        org_store,
        cache,
        organization_id,
        kid,
        clock,
        ids,
        inject_log_append_fault,
    )
    .await
}

async fn revoke_ticket_signing_key_inner<St, K, C, I>(
    org_store: &St,
    cache: Option<&TicketKeyOwnerCache<K>>,
    organization_id: &OrganizationId,
    kid: &str,
    clock: &C,
    ids: &I,
    inject_log_append_fault: bool,
) -> Result<KeyLifecycleTransitionReceipt, TicketKeyCustodyError>
where
    St: StatementStore,
    K: MlDsa65SigningKey,
    C: Clock,
    I: IdSource,
{
    let meta = read_key_meta(org_store, organization_id, kid)
        .await?
        .ok_or_else(|| TicketKeyCustodyError::KeyNotFound {
            kid: kid.to_owned(),
        })?;
    if meta.lifecycle == TicketKeyLifecycle::Revoked {
        return Err(TicketKeyCustodyError::InvalidLifecycleTransition {
            kid: kid.to_owned(),
            lifecycle: meta.lifecycle,
        });
    }
    let now_ms = clock.now().unix_millis();
    let now_rfc3339 = format_rfc3339_millis(now_ms)?;
    let event_id = ids.new_id().hyphenated().to_string();
    let batch = StatementBatch {
        statements: vec![
            GuardedStatement {
                statement: Statement {
                    sql: UPDATE_REVOKE_KEY_SQL,
                    args: vec![
                        sql_i64_checked(now_ms, "revoked_at_ms")?,
                        SqlValue::Text(now_rfc3339.clone()),
                        SqlValue::Text(kid.to_owned()),
                        SqlValue::Text(organization_id.as_str().to_owned()),
                    ],
                },
                expect: RowExpectation::Exactly(1),
            },
            append_revocation_log_statement(
                &event_id,
                &CentralRevocationEvent::TicketKeyRevoked {
                    kid: kid.to_owned(),
                },
                &now_rfc3339,
                inject_log_append_fault,
            )?,
        ],
        alarm: AlarmUpdate::Unchanged,
    };
    match org_store.run_batch(batch).await? {
        BatchOutcome::Applied { .. } => {
            if let Some(cache) = cache {
                cache.evict(kid);
            }
            let log_seq = read_latest_revocation_seq(org_store).await?;
            Ok(KeyLifecycleTransitionReceipt {
                kid: kid.to_owned(),
                lifecycle: TicketKeyLifecycle::Revoked,
                lifecycle_generation: meta.lifecycle_generation + 1,
                graced_previous_kid: None,
                log_seq,
            })
        }
        BatchOutcome::GuardFailed { .. }
        | BatchOutcome::ConstraintViolated { .. }
        | BatchOutcome::StatementRejected { .. } => {
            Err(TicketKeyCustodyError::TransactionRolledBack)
        }
    }
}
