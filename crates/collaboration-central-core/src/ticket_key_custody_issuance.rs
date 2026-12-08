//! Three-phase guarded ticket issuance primitive and atomic key-set snapshot
//! publication (Track 1 v5 §4.4, §5, V7, F7 & F8).

use crate::kek_ledger::{StatementStore, format_rfc3339_millis};
use crate::ticket_key_custody_sql::{
    GUARDED_RELEASE_CHECK_SQL, RESERVE_ISSUANCE_WATERMARK_SQL, read_active_key_full,
    read_atomic_snapshot_rows, read_key_meta, sql_i64_checked,
};
use crate::ticket_key_custody_types::{
    IssuedTicket, MIN_ISSUANCE_REMAINING_MS, TicketIssuanceClaims, TicketKeyCustodyError,
    TicketKeyLifecycle, TicketKeyOwnerCache, ValidatedKeySetSnapshot,
};
use crate::ticket_key_envelope::{
    EnvelopeCustodyError, KekDocument, KekId, StoredTicketKeyRow, TICKET_KEY_ALGORITHM,
    TICKET_KEY_PURPOSE, unwrap_and_derive_signing_key,
};
use central_storage::{
    AlarmUpdate, BatchOutcome, CorruptReason, GuardedStatement, RowExpectation, SqlValue,
    Statement, StatementBatch, StoreFailure,
};
use fleet_identity_protocol::OrganizationId;
use fleet_runtime_ports::{Aes256GcmKeyWrap, Clock, IdSource, MlDsa65Signing};
use std::future::Future;
use std::sync::Arc;
use uuid::Uuid;
use workspace_capability_ticket::{
    KeyAlgorithm, KeyPurpose, KeyValidationStatus, OrganizationId as TicketOrganizationId,
    TicketBody, TicketId, TicketKeyEntry, TicketKeyId, ValidatedTicketKeySet,
};

fn parse_ticket_org_id(raw: &str) -> Result<TicketOrganizationId, TicketKeyCustodyError> {
    let parsed = Uuid::parse_str(raw).map_err(|_| TicketKeyCustodyError::InvalidTicketClaims)?;
    TicketOrganizationId::from_bytes(*parsed.as_bytes())
        .map_err(|_| TicketKeyCustodyError::InvalidTicketClaims)
}

fn parse_ticket_key_id(raw: &str) -> Result<TicketKeyId, StoreFailure> {
    let parsed = Uuid::parse_str(raw).map_err(|_| StoreFailure::Corrupt {
        reason: CorruptReason::BadValue {
            column: "id".to_owned(),
        },
    })?;
    TicketKeyId::from_bytes(*parsed.as_bytes()).map_err(|_| StoreFailure::Corrupt {
        reason: CorruptReason::BadValue {
            column: "id".to_owned(),
        },
    })
}

/// Three-phase guarded ticket issuance primitive (Track 1 §5):
/// 1. Reserve durable `last_issued_expires_at_ms = max(current, expires_at_ms)` in tx 1.
/// 2. Unwrap/derive and sign outside the transaction.
/// 3. Guarded release in tx 2 checking lifecycle, generation, and `now + 60 s <= expires_at_ms`.
#[expect(
    clippy::too_many_arguments,
    reason = "explicit runtime ports keep core host-independent"
)]
pub async fn issue_workspace_capability_ticket<St, Sig, W, C, I>(
    org_store: &St,
    cache: Option<&TicketKeyOwnerCache<Sig::SigningKey>>,
    signing: &Sig,
    key_wrap: &W,
    keks: &KekDocument,
    organization_id: &OrganizationId,
    claims: &TicketIssuanceClaims,
    clock: &C,
    ids: &I,
) -> Result<IssuedTicket, TicketKeyCustodyError>
where
    St: StatementStore,
    Sig: MlDsa65Signing,
    W: Aes256GcmKeyWrap,
    C: Clock,
    I: IdSource,
{
    issue_workspace_capability_ticket_inner(
        org_store,
        cache,
        signing,
        key_wrap,
        keks,
        organization_id,
        claims,
        clock,
        ids,
        async {},
        async {},
    )
    .await
}

/// Test-only issuance variant with hooks after Phase 1 reserve (before signing)
/// and between Phase 2 sign and Phase 3 release (V7 interleavings (a)-(e), F7).
#[cfg(feature = "test-support")]
#[expect(
    clippy::too_many_arguments,
    reason = "explicit runtime ports plus test-only phase hooks"
)]
pub async fn issue_workspace_capability_ticket_with_hooks<St, Sig, W, C, I, H1, H2>(
    org_store: &St,
    cache: Option<&TicketKeyOwnerCache<Sig::SigningKey>>,
    signing: &Sig,
    key_wrap: &W,
    keks: &KekDocument,
    organization_id: &OrganizationId,
    claims: &TicketIssuanceClaims,
    clock: &C,
    ids: &I,
    after_reserve_before_sign: H1,
    between_sign_and_release: H2,
) -> Result<IssuedTicket, TicketKeyCustodyError>
where
    St: StatementStore,
    Sig: MlDsa65Signing,
    W: Aes256GcmKeyWrap,
    C: Clock,
    I: IdSource,
    H1: Future<Output = ()> + Send,
    H2: Future<Output = ()> + Send,
{
    issue_workspace_capability_ticket_inner(
        org_store,
        cache,
        signing,
        key_wrap,
        keks,
        organization_id,
        claims,
        clock,
        ids,
        after_reserve_before_sign,
        between_sign_and_release,
    )
    .await
}

#[expect(
    clippy::too_many_arguments,
    reason = "internal helper taking explicit runtime ports and hooks"
)]
async fn issue_workspace_capability_ticket_inner<St, Sig, W, C, I, H1, H2>(
    org_store: &St,
    cache: Option<&TicketKeyOwnerCache<Sig::SigningKey>>,
    signing: &Sig,
    key_wrap: &W,
    keks: &KekDocument,
    organization_id: &OrganizationId,
    claims: &TicketIssuanceClaims,
    clock: &C,
    ids: &I,
    after_reserve_before_sign: H1,
    between_sign_and_release: H2,
) -> Result<IssuedTicket, TicketKeyCustodyError>
where
    St: StatementStore,
    Sig: MlDsa65Signing,
    W: Aes256GcmKeyWrap,
    C: Clock,
    I: IdSource,
    H1: Future<Output = ()> + Send,
    H2: Future<Output = ()> + Send,
{
    let expires_at_i64 = i64::try_from(claims.expires_at_ms)
        .map_err(|_| TicketKeyCustodyError::InvalidTicketClaims)?;
    let ticket_org = parse_ticket_org_id(organization_id.as_str())?;

    // Phase 1: select Active key and commit durable MAX watermark BEFORE signing.
    let active = read_active_key_full(org_store, organization_id, TICKET_KEY_PURPOSE)
        .await?
        .ok_or(TicketKeyCustodyError::NoActiveSigningKey)?;
    let reserved_gen = active.lifecycle_generation;
    let ticket_kid = parse_ticket_key_id(&active.kid)?;
    let ticket_id = TicketId::from_bytes(*ids.new_id().as_bytes())
        .map_err(|_| TicketKeyCustodyError::InvalidTicketClaims)?;
    let body = TicketBody::try_new(
        ticket_kid,
        ticket_id,
        ticket_org,
        claims.person_id,
        claims.machine_id,
        claims.issued_at_ms,
        claims.expires_at_ms,
        claims.organization_revision,
        claims.person_revision,
        claims.grants.clone(),
    )
    .map_err(|_| TicketKeyCustodyError::InvalidTicketClaims)?;

    let reserve_now = format_rfc3339_millis(clock.now().unix_millis())?;
    let reserve_batch = StatementBatch {
        statements: vec![GuardedStatement {
            statement: Statement {
                sql: RESERVE_ISSUANCE_WATERMARK_SQL,
                args: vec![
                    sql_i64_checked(expires_at_i64, "last_issued_expires_at_ms")?,
                    sql_i64_checked(expires_at_i64, "last_issued_expires_at_ms")?,
                    SqlValue::Text(reserve_now),
                    SqlValue::Text(active.kid.clone()),
                    SqlValue::Text(organization_id.as_str().to_owned()),
                    sql_i64_checked(reserved_gen, "lifecycle_generation")?,
                ],
            },
            expect: RowExpectation::Exactly(1),
        }],
        alarm: AlarmUpdate::Unchanged,
    };
    match org_store.run_batch(reserve_batch).await? {
        BatchOutcome::Applied { .. } => {}
        BatchOutcome::GuardFailed { .. }
        | BatchOutcome::ConstraintViolated { .. }
        | BatchOutcome::StatementRejected { .. } => {
            return Err(TicketKeyCustodyError::IssuanceConflict);
        }
    }

    after_reserve_before_sign.await;

    // Phase 2: unwrap + derive + sign OUTSIDE the store transaction.
    let (signing_handle, derived_pk) = match cache
        .and_then(|c| c.get_verified(&active.kid, keks, &active.wrapped_seed, &active.public_key))
    {
        Some(hit) => hit,
        None => {
            let stored = StoredTicketKeyRow {
                kid: &active.kid,
                organization_id: &active.organization_id,
                key_purpose: &active.key_purpose,
                algorithm: &active.algorithm,
                public_key: &active.public_key,
                wrapped_seed: &active.wrapped_seed,
                kek_id: &active.kek_id,
            };
            let validated =
                unwrap_and_derive_signing_key(signing, key_wrap, keks, organization_id, &stored)
                    .await
                    .map_err(|error| TicketKeyCustodyError::Custody {
                        kid: active.kid.clone(),
                        error,
                    })?;
            let pk = Box::new(*validated.derived_public_key());
            let handle = if let Some(c) = cache {
                let kek_id =
                    KekId::parse(&active.kek_id).map_err(|_| TicketKeyCustodyError::Custody {
                        kid: active.kid.clone(),
                        error: EnvelopeCustodyError::SigningKeyTampered,
                    })?;
                c.insert_validated(
                    kek_id,
                    active.wrapped_seed.clone(),
                    active.public_key.clone(),
                    validated,
                )
            } else {
                Arc::new(validated.into_signing_key())
            };
            (handle, pk)
        }
    };

    let signed_message = body.signed_message();
    let signature = signing
        .sign_ml_dsa_65(&signing_handle, &signed_message)
        .await
        .map_err(|_| TicketKeyCustodyError::Custody {
            kid: active.kid.clone(),
            error: EnvelopeCustodyError::CryptoFailure,
        })?;
    let token = body.encode_signed_token(&signature);

    between_sign_and_release.await;

    // Phase 3: guarded release in a second serialized store transaction.
    let release_now_ms = clock.now().unix_millis();
    let release_now_rfc3339 = format_rfc3339_millis(release_now_ms)?;
    let release_batch = StatementBatch {
        statements: vec![GuardedStatement {
            statement: Statement {
                sql: GUARDED_RELEASE_CHECK_SQL,
                args: vec![
                    SqlValue::Text(release_now_rfc3339),
                    SqlValue::Text(active.kid.clone()),
                    SqlValue::Text(organization_id.as_str().to_owned()),
                    sql_i64_checked(reserved_gen, "lifecycle_generation")?,
                    sql_i64_checked(reserved_gen + 1, "lifecycle_generation")?,
                ],
            },
            expect: RowExpectation::Exactly(1),
        }],
        alarm: AlarmUpdate::Unchanged,
    };
    match org_store.run_batch(release_batch).await? {
        BatchOutcome::Applied { .. } => {}
        BatchOutcome::GuardFailed { .. }
        | BatchOutcome::ConstraintViolated { .. }
        | BatchOutcome::StatementRejected { .. } => {
            return Err(TicketKeyCustodyError::IssuanceConflict);
        }
    }

    // Condition (iii): injected clock must satisfy `now + 60_000 <= expires_at_ms`.
    if !release_now_ms
        .checked_add(MIN_ISSUANCE_REMAINING_MS)
        .is_some_and(|min_expires| min_expires <= expires_at_i64)
    {
        return Err(TicketKeyCustodyError::IssuanceExpired);
    }

    let post_meta = read_key_meta(org_store, organization_id, &active.kid)
        .await?
        .ok_or(TicketKeyCustodyError::IssuanceConflict)?;
    if matches!(
        post_meta.lifecycle,
        TicketKeyLifecycle::Retired | TicketKeyLifecycle::Revoked
    ) {
        return Err(TicketKeyCustodyError::IssuanceConflict);
    }

    Ok(IssuedTicket {
        token,
        kid: active.kid,
        lifecycle_at_release: post_meta.lifecycle,
        derived_public_key: derived_pk,
    })
}

/// Reads `(ValidatedTicketKeySet, cut_seq)` from ONE atomic SQL snapshot read,
/// taking every published public key ONLY from §4.3 unwrap-and-derive (§4.4).
pub async fn read_validated_key_set_snapshot<St, Sig, W>(
    org_store: &St,
    cache: Option<&TicketKeyOwnerCache<Sig::SigningKey>>,
    signing: &Sig,
    key_wrap: &W,
    keks: &KekDocument,
    organization_id: &OrganizationId,
) -> Result<ValidatedKeySetSnapshot, TicketKeyCustodyError>
where
    St: StatementStore,
    Sig: MlDsa65Signing,
    W: Aes256GcmKeyWrap,
{
    read_validated_key_set_snapshot_inner(
        org_store,
        cache,
        signing,
        key_wrap,
        keks,
        organization_id,
        async {},
    )
    .await
}

/// Test-only snapshot variant pausing AFTER the single SQL snapshot read and
/// BEFORE async unwrap-and-derive completes (F8 snapshot cut proof).
#[cfg(feature = "test-support")]
pub async fn read_validated_key_set_snapshot_with_hook<St, Sig, W, Hook>(
    org_store: &St,
    cache: Option<&TicketKeyOwnerCache<Sig::SigningKey>>,
    signing: &Sig,
    key_wrap: &W,
    keks: &KekDocument,
    organization_id: &OrganizationId,
    after_sql_read_before_validate: Hook,
) -> Result<ValidatedKeySetSnapshot, TicketKeyCustodyError>
where
    St: StatementStore,
    Sig: MlDsa65Signing,
    W: Aes256GcmKeyWrap,
    Hook: Future<Output = ()> + Send,
{
    read_validated_key_set_snapshot_inner(
        org_store,
        cache,
        signing,
        key_wrap,
        keks,
        organization_id,
        after_sql_read_before_validate,
    )
    .await
}

async fn read_validated_key_set_snapshot_inner<St, Sig, W, Hook>(
    org_store: &St,
    cache: Option<&TicketKeyOwnerCache<Sig::SigningKey>>,
    signing: &Sig,
    key_wrap: &W,
    keks: &KekDocument,
    organization_id: &OrganizationId,
    after_sql_read_before_validate: Hook,
) -> Result<ValidatedKeySetSnapshot, TicketKeyCustodyError>
where
    St: StatementStore,
    Sig: MlDsa65Signing,
    W: Aes256GcmKeyWrap,
    Hook: Future<Output = ()> + Send,
{
    let (cut_seq, rows) =
        read_atomic_snapshot_rows(org_store, organization_id, TICKET_KEY_PURPOSE).await?;

    after_sql_read_before_validate.await;

    let mut entries = Vec::with_capacity(rows.len());
    let mut derived_keys = Vec::with_capacity(rows.len());
    for row in rows {
        let derived_pk = match cache
            .and_then(|c| c.get_verified(&row.kid, keks, &row.wrapped_seed, &row.public_key))
        {
            Some((_handle, pk)) => pk,
            None => {
                let stored = StoredTicketKeyRow {
                    kid: &row.kid,
                    organization_id: &row.organization_id,
                    key_purpose: &row.key_purpose,
                    algorithm: &row.algorithm,
                    public_key: &row.public_key,
                    wrapped_seed: &row.wrapped_seed,
                    kek_id: &row.kek_id,
                };
                let validated = unwrap_and_derive_signing_key(
                    signing,
                    key_wrap,
                    keks,
                    organization_id,
                    &stored,
                )
                .await
                .map_err(|error| TicketKeyCustodyError::Custody {
                    kid: row.kid.clone(),
                    error,
                })?;
                let pk = Box::new(*validated.derived_public_key());
                if let Some(c) = cache {
                    let kek_id =
                        KekId::parse(&row.kek_id).map_err(|_| TicketKeyCustodyError::Custody {
                            kid: row.kid.clone(),
                            error: EnvelopeCustodyError::SigningKeyTampered,
                        })?;
                    let _ = c.insert_validated(
                        kek_id,
                        row.wrapped_seed.clone(),
                        row.public_key.clone(),
                        validated,
                    );
                }
                pk
            }
        };

        let kid_typed = parse_ticket_key_id(&row.kid)?;
        let alg = if row.algorithm == TICKET_KEY_ALGORITHM {
            KeyAlgorithm::MlDsa65
        } else {
            return Err(TicketKeyCustodyError::Custody {
                kid: row.kid,
                error: EnvelopeCustodyError::SigningKeyTampered,
            });
        };
        entries.push(TicketKeyEntry {
            kid: kid_typed,
            algorithm: alg,
            purpose: KeyPurpose::WorkspaceCapabilityTicket,
            state: row.lifecycle.to_ticket_key_state(),
            public_key: derived_pk.to_vec(),
            validation: KeyValidationStatus::ValidatedByUnwrapAndDerive,
        });
        derived_keys.push((row.kid, row.lifecycle, derived_pk));
    }

    let key_set_generation = u64::try_from(cut_seq).map_err(|_| StoreFailure::Corrupt {
        reason: CorruptReason::BadValue {
            column: "cut_seq".to_owned(),
        },
    })?;
    let key_set = ValidatedTicketKeySet::try_new(key_set_generation, entries).map_err(|_| {
        TicketKeyCustodyError::Custody {
            kid: String::new(),
            error: EnvelopeCustodyError::SigningKeyTampered,
        }
    })?;
    Ok(ValidatedKeySetSnapshot {
        cut_seq,
        key_set,
        derived_keys,
    })
}
