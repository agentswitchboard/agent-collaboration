//! Three-phase guarded ticket issuance primitive and atomic key-set snapshot
//! publication (Track 1 v5 §4.4, §5, V7, F7 & F8).

use crate::kek_ledger::{
    SerializedStoreTx, SerializedTransactionStore, SerializedTxWork, StatementStore,
    format_rfc3339_millis,
};
use crate::ticket_key_custody_sql::{
    ActiveKeyRow, GUARDED_RELEASE_CHECK_SQL, RESERVE_ISSUANCE_WATERMARK_SQL,
    SELECT_ACTIVE_KEY_FULL_SQL, SELECT_KEY_META_SQL, decode_active_key_row, decode_key_meta_row,
    read_atomic_snapshot_rows, sql_i64_checked,
};
use crate::ticket_key_custody_types::{
    IssuedTicket, MIN_ISSUANCE_REMAINING_MS, TicketIssuanceClaims, TicketKeyCustodyError,
    TicketKeyLifecycle, TicketKeyOwnerCache, ValidatedKeySetSnapshot,
};
use crate::ticket_key_envelope::{
    EnvelopeCustodyError, KekDocument, KekId, StoredTicketKeyRow, TICKET_KEY_ALGORITHM,
    TICKET_KEY_PURPOSE, unwrap_and_derive_signing_key,
};
use central_storage::{CorruptReason, SqlValue, Statement, StoreFailure};
use fleet_identity_protocol::OrganizationId;
use fleet_runtime_ports::{Aes256GcmKeyWrap, Clock, IdSource, MlDsa65Signing};
use std::future::Future;
use std::ops::ControlFlow;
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

/// Phase 1 (Track 1 v5 §5): in ONE serialized owning-store transaction, select
/// the `Active` key, read its `lifecycle_generation`, and commit
/// `last_issued_expires_at_ms = max(current, ticket.expires_at_ms)` before signing.
struct ReserveActiveKeyWork<C> {
    organization_id: String,
    expires_at_i64: i64,
    clock: C,
}

impl<C: Clock + 'static> SerializedTxWork<ActiveKeyRow, TicketKeyCustodyError>
    for ReserveActiveKeyWork<C>
{
    async fn run<Tx: SerializedStoreTx>(
        self,
        tx: &mut Tx,
    ) -> Result<ControlFlow<TicketKeyCustodyError, ActiveKeyRow>, StoreFailure> {
        let outcome = tx
            .read(Statement {
                sql: SELECT_ACTIVE_KEY_FULL_SQL,
                args: vec![
                    SqlValue::Text(self.organization_id.clone()),
                    SqlValue::Text(TICKET_KEY_PURPOSE.to_owned()),
                ],
            })
            .await?;
        let Some(row) = outcome.rows.first() else {
            return Ok(ControlFlow::Break(
                TicketKeyCustodyError::NoActiveSigningKey,
            ));
        };
        let active = decode_active_key_row(row)?;
        let reserve_now = format_rfc3339_millis(self.clock.now().unix_millis())?;
        let affected = tx
            .execute(Statement {
                sql: RESERVE_ISSUANCE_WATERMARK_SQL,
                args: vec![
                    sql_i64_checked(self.expires_at_i64, "last_issued_expires_at_ms")?,
                    sql_i64_checked(self.expires_at_i64, "last_issued_expires_at_ms")?,
                    SqlValue::Text(reserve_now),
                    SqlValue::Text(active.kid.clone()),
                    SqlValue::Text(self.organization_id),
                    sql_i64_checked(active.lifecycle_generation, "lifecycle_generation")?,
                ],
            })
            .await?;
        if affected != 1 {
            return Ok(ControlFlow::Break(TicketKeyCustodyError::IssuanceConflict));
        }
        Ok(ControlFlow::Continue(active))
    }
}

/// Phase 3 (Track 1 v5 §5): in ONE second serialized owning-store transaction,
/// re-read the key AND sample the injected clock inside the transaction.
/// Release only if (i) `lifecycle ∉ {Revoked, Retired}`, (ii) `Active` at `G`
/// or `Grace` at `G + 1`, and (iii) `now + 60_000 <= expires_at_ms`.
struct GuardedReleaseWork<C> {
    organization_id: String,
    kid: String,
    reserved_gen: i64,
    expires_at_i64: i64,
    clock: C,
}

impl<C: Clock + 'static> SerializedTxWork<TicketKeyLifecycle, TicketKeyCustodyError>
    for GuardedReleaseWork<C>
{
    async fn run<Tx: SerializedStoreTx>(
        self,
        tx: &mut Tx,
    ) -> Result<ControlFlow<TicketKeyCustodyError, TicketKeyLifecycle>, StoreFailure> {
        let outcome = tx
            .read(Statement {
                sql: SELECT_KEY_META_SQL,
                args: vec![
                    SqlValue::Text(self.kid.clone()),
                    SqlValue::Text(self.organization_id.clone()),
                ],
            })
            .await?;
        let Some(row) = outcome.rows.first() else {
            return Ok(ControlFlow::Break(TicketKeyCustodyError::IssuanceConflict));
        };
        let meta = decode_key_meta_row(row)?;
        let lifecycle_allowed = match meta.lifecycle {
            TicketKeyLifecycle::Active => meta.lifecycle_generation == self.reserved_gen,
            TicketKeyLifecycle::Grace => self
                .reserved_gen
                .checked_add(1)
                .is_some_and(|expected| meta.lifecycle_generation == expected),
            TicketKeyLifecycle::Staged
            | TicketKeyLifecycle::Retired
            | TicketKeyLifecycle::Revoked => false,
        };
        if !lifecycle_allowed {
            return Ok(ControlFlow::Break(TicketKeyCustodyError::IssuanceConflict));
        }

        // Sample the injected clock INSIDE the serialized release transaction.
        let release_now_ms = self.clock.now().unix_millis();
        if !release_now_ms
            .checked_add(MIN_ISSUANCE_REMAINING_MS)
            .is_some_and(|min_expires| min_expires <= self.expires_at_i64)
        {
            return Ok(ControlFlow::Break(TicketKeyCustodyError::IssuanceExpired));
        }

        let release_now_rfc3339 = format_rfc3339_millis(release_now_ms)?;
        let next_gen = self
            .reserved_gen
            .checked_add(1)
            .ok_or(StoreFailure::Corrupt {
                reason: CorruptReason::BadValue {
                    column: "lifecycle_generation".to_owned(),
                },
            })?;
        let affected = tx
            .execute(Statement {
                sql: GUARDED_RELEASE_CHECK_SQL,
                args: vec![
                    SqlValue::Text(release_now_rfc3339),
                    SqlValue::Text(self.kid),
                    SqlValue::Text(self.organization_id),
                    sql_i64_checked(self.reserved_gen, "lifecycle_generation")?,
                    sql_i64_checked(next_gen, "lifecycle_generation")?,
                ],
            })
            .await?;
        if affected != 1 {
            return Ok(ControlFlow::Break(TicketKeyCustodyError::IssuanceConflict));
        }
        Ok(ControlFlow::Continue(meta.lifecycle))
    }
}

/// Three-phase guarded ticket issuance primitive (Track 1 §5):
/// 1. In one serialized transaction: select Active key, read `G`, and commit
///    `last_issued_expires_at_ms = max(current, expires_at_ms)` before signing.
/// 2. Unwrap/derive (validated against full row binding) and sign outside tx.
/// 3. In a second serialized transaction: re-read key and sample injected clock,
///    releasing only if Active@G or Grace@(G+1) and `now + 60 s <= expires_at_ms`.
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
    St: SerializedTransactionStore,
    Sig: MlDsa65Signing,
    W: Aes256GcmKeyWrap,
    C: Clock + Clone + 'static,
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
    St: SerializedTransactionStore,
    Sig: MlDsa65Signing,
    W: Aes256GcmKeyWrap,
    C: Clock + Clone + 'static,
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
    St: SerializedTransactionStore,
    Sig: MlDsa65Signing,
    W: Aes256GcmKeyWrap,
    C: Clock + Clone + 'static,
    I: IdSource,
    H1: Future<Output = ()> + Send,
    H2: Future<Output = ()> + Send,
{
    let expires_at_i64 = i64::try_from(claims.expires_at_ms)
        .map_err(|_| TicketKeyCustodyError::InvalidTicketClaims)?;
    let ticket_org = parse_ticket_org_id(organization_id.as_str())?;
    let ticket_id = TicketId::from_bytes(*ids.new_id().as_bytes())
        .map_err(|_| TicketKeyCustodyError::InvalidTicketClaims)?;

    // Validate claims before reserving a durable watermark.
    let probe_kid = TicketKeyId::from_bytes(*ids.new_id().as_bytes())
        .map_err(|_| TicketKeyCustodyError::InvalidTicketClaims)?;
    let _ = TicketBody::try_new(
        probe_kid,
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

    // Capture cache eviction epoch BEFORE Phase 1 Reserve so an intervening
    // retire/revoke invalidation wins over in-flight cache population (F2).
    let cache_epoch = cache.map(TicketKeyOwnerCache::snapshot_epoch);

    // Phase 1: select Active key, read G, and commit durable MAX watermark in ONE transaction.
    let active = match org_store
        .run_serialized(ReserveActiveKeyWork {
            organization_id: organization_id.as_str().to_owned(),
            expires_at_i64,
            clock: clock.clone(),
        })
        .await?
    {
        ControlFlow::Continue(active) => active,
        ControlFlow::Break(err) => return Err(err),
    };
    let reserved_gen = active.lifecycle_generation;
    let ticket_kid = parse_ticket_key_id(&active.kid)?;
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

    after_reserve_before_sign.await;

    // Phase 2: unwrap + derive + sign OUTSIDE the store transaction.
    let stored = StoredTicketKeyRow {
        kid: &active.kid,
        organization_id: &active.organization_id,
        key_purpose: &active.key_purpose,
        algorithm: &active.algorithm,
        public_key: &active.public_key,
        wrapped_seed: &active.wrapped_seed,
        kek_id: &active.kek_id,
    };
    let (signing_handle, derived_pk) = match cache
        .and_then(|c| c.get_verified(organization_id, keks, &stored))
    {
        Some(hit) => hit,
        None => {
            let validated =
                unwrap_and_derive_signing_key(signing, key_wrap, keks, organization_id, &stored)
                    .await
                    .map_err(|error| TicketKeyCustodyError::Custody {
                        kid: active.kid.clone(),
                        error,
                    })?;
            let pk = Box::new(*validated.derived_public_key());
            let handle = if let (Some(c), Some(observed_epoch)) = (cache, cache_epoch) {
                let kek_id =
                    KekId::parse(&active.kek_id).map_err(|_| TicketKeyCustodyError::Custody {
                        kid: active.kid.clone(),
                        error: EnvelopeCustodyError::SigningKeyTampered,
                    })?;
                c.insert_validated(observed_epoch, &stored, kek_id, validated)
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

    // Phase 3: guarded release in a second serialized store transaction, sampling
    // the injected clock and validating lifecycle + 60 s deadline inside the tx.
    let lifecycle_at_release = match org_store
        .run_serialized(GuardedReleaseWork {
            organization_id: organization_id.as_str().to_owned(),
            kid: active.kid.clone(),
            reserved_gen,
            expires_at_i64,
            clock: clock.clone(),
        })
        .await?
    {
        ControlFlow::Continue(lifecycle) => lifecycle,
        ControlFlow::Break(err) => return Err(err),
    };

    Ok(IssuedTicket {
        token,
        kid: active.kid,
        lifecycle_at_release,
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
    // Capture cache eviction epoch BEFORE the SQL snapshot read so an
    // intervening retire/revoke invalidation wins over in-flight population (F2).
    let cache_epoch = cache.map(TicketKeyOwnerCache::snapshot_epoch);

    let (cut_seq, rows) =
        read_atomic_snapshot_rows(org_store, organization_id, TICKET_KEY_PURPOSE).await?;

    after_sql_read_before_validate.await;

    let mut entries = Vec::with_capacity(rows.len());
    let mut derived_keys = Vec::with_capacity(rows.len());
    for row in rows {
        let stored = StoredTicketKeyRow {
            kid: &row.kid,
            organization_id: &row.organization_id,
            key_purpose: &row.key_purpose,
            algorithm: &row.algorithm,
            public_key: &row.public_key,
            wrapped_seed: &row.wrapped_seed,
            kek_id: &row.kek_id,
        };
        let derived_pk = match cache.and_then(|c| c.get_verified(organization_id, keks, &stored)) {
            Some((_handle, pk)) => pk,
            None => {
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
                if let (Some(c), Some(observed_epoch)) = (cache, cache_epoch) {
                    let kek_id =
                        KekId::parse(&row.kek_id).map_err(|_| TicketKeyCustodyError::Custody {
                            kid: row.kid.clone(),
                            error: EnvelopeCustodyError::SigningKeyTampered,
                        })?;
                    let _ = c.insert_validated(observed_epoch, &stored, kek_id, validated);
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
