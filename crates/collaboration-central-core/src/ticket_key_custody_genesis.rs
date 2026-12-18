//! Only a committed initial stamp authorizes the organization's first key.
//! The ledger reservation and seal happen outside the organization transaction.
//! The conditional insert and provenance update recheck both fences at commit.

use crate::kek_ledger::{
    KekLedgerPort, KekReservation, SerializedStoreTx, SerializedTransactionStore, SerializedTxWork,
    decode_i64_col, decode_opt_text_col, decode_text_col, format_rfc3339_millis,
};
use crate::org_kek_fence::{fenced_insert_ticket_key_statement, read_org_floor_state};
use crate::ticket_key_custody_issuance::issue_workspace_capability_ticket;
use crate::ticket_key_custody_sql::{
    READ_LATEST_REVOCATION_SEQ_SQL, SELECT_ACTIVE_KEY_ID_SQL, SELECT_KEY_META_SQL,
    UPDATE_ACTIVATE_STAGED_SQL, append_revocation_log_statement, decode_key_meta_row,
    sql_i64_checked,
};
use crate::ticket_key_custody_types::{
    CentralRevocationEvent, IssuedTicket, KeyLifecycleTransitionReceipt, STAGE_INTERVAL_MS,
    StagedKeyReceipt, TicketIssuanceClaims, TicketKeyCustodyError as Error, TicketKeyLifecycle,
    TicketKeyOwnerCache,
};
use crate::ticket_key_envelope::{
    EnvelopeCustodyError, KekDocument, SealedSigningSeed, TICKET_KEY_ALGORITHM, TICKET_KEY_PURPOSE,
    seal_signing_seed,
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use central_storage::{
    AlarmUpdate, GuardedStatement, RowExpectation, SqlValue, Statement, StatementBatch,
    StoreFailure,
};
use fleet_identity_protocol::OrganizationId;
use fleet_runtime_ports::{
    Aes256GcmKeyWrap, Clock, IdSource, MlDsa65Signing, canonical_uuid_v7,
    workspace_decode_error::corrupt,
};
use std::ops::ControlFlow::{self, Break, Continue};

// Both indexed lookups matter: a malformed slot on the expected row must be
// reported as corruption, not mistaken for an organization without provenance.
const READ_GENESIS: &str = "SELECT id, singleton_slot, organization_id, status, genesis_kid
    FROM ticket_signing_genesis_state WHERE singleton_slot = 'org' OR id = ?";
const ANY_KEY: &str =
    "SELECT 1 FROM ticket_signing_keys WHERE organization_id = ? AND key_purpose = ? LIMIT 1";
const INSERT_FIRST_KEY: &str = concat!(
    include_str!("fenced_insert_ticket_key.sql"),
    " AND NOT EXISTS (SELECT 1 FROM ticket_signing_keys WHERE organization_id = ? AND key_purpose = ?)"
);
const MARK_STAGED: &str = "UPDATE ticket_signing_genesis_state SET status = 'staged', genesis_kid = ?, updated_at = ?
    WHERE singleton_slot = 'org' AND organization_id = ? AND status = 'pending_stage' AND genesis_kid IS NULL";
const MARK_ACTIVATED: &str =
    "UPDATE ticket_signing_genesis_state SET status = 'activated', updated_at = ?
    WHERE singleton_slot = 'org' AND organization_id = ? AND status = 'staged' AND genesis_kid = ?";

/// The host's existing custody ports, borrowed for one request.
pub struct GenesisCustody<'a, St, L, Sig, W, C, I> {
    pub store: &'a St,
    pub ledger: &'a L,
    pub signing: &'a Sig,
    pub key_wrap: &'a W,
    pub keks: &'a KekDocument,
    pub organization: &'a OrganizationId,
    pub clock: &'a C,
    pub ids: &'a I,
}

#[derive(Debug)]
pub enum GenesisStageOutcome {
    NotPending,
    Staged {
        receipt: StagedKeyReceipt,
        staged_at_ms: i64,
    },
}

#[derive(Debug, PartialEq, Eq)]
enum GenesisState {
    Pending,
    Staged(String),
    Activated,
}

fn genesis_query(org: &OrganizationId) -> Statement {
    Statement {
        sql: READ_GENESIS,
        args: vec![SqlValue::Text(org.as_str().to_owned())],
    }
}

fn decode_genesis(
    org: &OrganizationId,
    rows: &[Vec<SqlValue>],
) -> Result<Option<GenesisState>, StoreFailure> {
    let row = match rows {
        [] => return Ok(None),
        [row] => row,
        _ => return Err(corrupt("ticket_signing_genesis_state.singleton_slot")),
    };
    if decode_text_col(row.first(), "id")? != org.as_str()
        || decode_text_col(row.get(2), "organization_id")? != org.as_str()
    {
        return Err(corrupt("ticket_signing_genesis_state.organization_id"));
    }
    if decode_text_col(row.get(1), "singleton_slot")? != "org" {
        return Err(corrupt("ticket_signing_genesis_state.singleton_slot"));
    }
    let status = decode_text_col(row.get(3), "status")?;
    let kid = decode_opt_text_col(row.get(4), "genesis_kid")?;
    match (status.as_str(), kid) {
        ("pending_stage", None) => Ok(Some(GenesisState::Pending)),
        ("staged", Some(kid)) if canonical_uuid_v7(&kid) => Ok(Some(GenesisState::Staged(kid))),
        ("activated", Some(kid)) if canonical_uuid_v7(&kid) => Ok(Some(GenesisState::Activated)),
        ("pending_stage" | "staged" | "activated", _) => {
            Err(corrupt("ticket_signing_genesis_state.genesis_kid"))
        }
        _ => Err(corrupt("ticket_signing_genesis_state.status")),
    }
}

fn purpose_args(org: &OrganizationId) -> [SqlValue; 2] {
    [
        SqlValue::Text(org.as_str().to_owned()),
        SqlValue::Text(TICKET_KEY_PURPOSE.to_owned()),
    ]
}

struct CheckPending(OrganizationId);

impl SerializedTxWork<bool, Error> for CheckPending {
    async fn run<Tx: SerializedStoreTx>(
        self,
        tx: &mut Tx,
    ) -> Result<ControlFlow<Error, bool>, StoreFailure> {
        let rows = tx.read(genesis_query(&self.0)).await?;
        if decode_genesis(&self.0, &rows.rows)? != Some(GenesisState::Pending) {
            return Ok(Continue(false));
        }
        let keys = tx
            .read(Statement {
                sql: ANY_KEY,
                args: purpose_args(&self.0).into(),
            })
            .await?;
        Ok(Continue(keys.rows.is_empty()))
    }
}

fn exactly_one(sql: &'static str, args: Vec<SqlValue>) -> GuardedStatement {
    GuardedStatement {
        statement: Statement { sql, args },
        expect: RowExpectation::Exactly(1),
    }
}

// Read the event sequence before releasing the transaction. A later MAX(seq)
// could describe a different event or fail after a successful commit.
struct GenesisCommit(StatementBatch);

impl GenesisCommit {
    fn new(key: GuardedStatement, event: GuardedStatement, provenance: GuardedStatement) -> Self {
        Self(StatementBatch {
            statements: vec![key, event, provenance],
            alarm: AlarmUpdate::Unchanged,
        })
    }
}

impl SerializedTxWork<i64, Error> for GenesisCommit {
    async fn run<Tx: SerializedStoreTx>(
        self,
        tx: &mut Tx,
    ) -> Result<ControlFlow<Error, i64>, StoreFailure> {
        for guarded in self.0.statements {
            if !guarded.expect.admits(tx.execute(guarded.statement).await?) {
                return Ok(Break(Error::TransactionRolledBack));
            }
        }
        let result = tx
            .read(Statement {
                sql: READ_LATEST_REVOCATION_SEQ_SQL,
                args: Vec::new(),
            })
            .await?;
        Ok(Continue(decode_i64_col(
            result.rows.first().and_then(|row| row.first()),
            "seq",
        )?))
    }
}

/// Stages at most one first key. A lost race never publishes a second event.
pub async fn stage_genesis_ticket_signing_key_if_pending<St, L, Sig, W, C, I>(
    custody: &GenesisCustody<'_, St, L, Sig, W, C, I>,
) -> Result<GenesisStageOutcome, Error>
where
    St: SerializedTransactionStore,
    L: KekLedgerPort,
    Sig: MlDsa65Signing,
    W: Aes256GcmKeyWrap,
    C: Clock + Clone + 'static,
    I: IdSource,
{
    let org = custody.organization;
    let store = custody.store;
    match store.run_serialized(CheckPending(org.clone())).await? {
        Continue(false) => return Ok(GenesisStageOutcome::NotPending),
        Break(error) => return Err(error),
        Continue(true) => {}
    }
    let reservation = custody
        .ledger
        .reserve(custody.keks.write_generation())
        .await?;
    let seed = custody
        .signing
        .generate_ml_dsa_65_seed()
        .map_err(|_| Error::Custody {
            kid: String::new(),
            error: EnvelopeCustodyError::CryptoFailure,
        })?;
    let kid = custody.ids.new_id().hyphenated().to_string();
    let sealed = seal_signing_seed(
        custody.signing,
        custody.key_wrap,
        custody.keks,
        org,
        &kid,
        &seed,
    )
    .await
    .map_err(|error| Error::Custody {
        kid: kid.clone(),
        error,
    })?;
    drop(seed);
    let generation = reservation.generation;
    let stage = CommitStage {
        organization: org.clone(),
        kid,
        sealed,
        reservation,
        event_id: custody.ids.new_id().to_string(),
        clock: custody.clock.clone(),
    };
    match store.run_serialized(stage).await? {
        Continue(outcome) => Ok(outcome),
        Break(error) => {
            let rows = store.read(genesis_query(org)).await?;
            if matches!(
                decode_genesis(org, &rows.rows)?,
                Some(GenesisState::Staged(_) | GenesisState::Activated)
            ) {
                return Ok(GenesisStageOutcome::NotPending);
            }
            if let Some(floor) = read_org_floor_state(store).await?
                && floor.kek_commit_floor_generation > generation
            {
                return Err(Error::StaleKekWriter {
                    reservation_generation: generation,
                    org_floor_generation: floor.kek_commit_floor_generation,
                });
            }
            Err(error)
        }
    }
}

struct CommitStage<C> {
    organization: OrganizationId,
    kid: String,
    sealed: SealedSigningSeed,
    reservation: KekReservation,
    event_id: String,
    clock: C,
}

impl<C> CommitStage<C> {
    fn statements(&self, now: i64) -> Result<GenesisCommit, Error> {
        let org = &self.organization;
        let stamp = format_rfc3339_millis(now)?;
        let mut insert = fenced_insert_ticket_key_statement(
            org,
            &self.kid,
            &self.sealed,
            &self.reservation,
            now,
            &stamp,
        )?;
        insert.statement.sql = INSERT_FIRST_KEY;
        insert.statement.args.extend(purpose_args(org));
        let event = append_revocation_log_statement(
            &self.event_id,
            &CentralRevocationEvent::TicketKeyStaged {
                kid: self.kid.clone(),
                public_key_b64url: URL_SAFE_NO_PAD.encode(self.sealed.derived_public_key()),
            },
            &stamp,
            false,
        )?;
        let provenance = exactly_one(
            MARK_STAGED,
            vec![
                SqlValue::Text(self.kid.clone()),
                SqlValue::Text(stamp),
                SqlValue::Text(org.as_str().to_owned()),
            ],
        );

        Ok(GenesisCommit::new(insert, event, provenance))
    }
}

impl<C: Clock + 'static> SerializedTxWork<GenesisStageOutcome, Error> for CommitStage<C> {
    async fn run<Tx: SerializedStoreTx>(
        self,
        tx: &mut Tx,
    ) -> Result<ControlFlow<Error, GenesisStageOutcome>, StoreFailure> {
        // Time queued for the write gate cannot count toward the stage interval.
        let staged_at_ms = self.clock.now().unix_millis();
        let commit = match self.statements(staged_at_ms) {
            Ok(commit) => commit,
            Err(error) => return Ok(Break(error)),
        };
        let result = commit.run(tx).await?;
        Ok(result.map_continue(|log_seq| GenesisStageOutcome::Staged {
            receipt: StagedKeyReceipt {
                kid: self.kid,
                kek_id: self.sealed.kek_id().clone(),
                derived_public_key: Box::new(*self.sealed.derived_public_key()),
                log_seq,
            },
            staged_at_ms,
        }))
    }
}

struct ActivateGenesis<C> {
    organization: OrganizationId,
    event_id: String,
    clock: C,
}

impl<C: Clock + 'static> SerializedTxWork<KeyLifecycleTransitionReceipt, Error>
    for ActivateGenesis<C>
{
    async fn run<Tx: SerializedStoreTx>(
        self,
        tx: &mut Tx,
    ) -> Result<ControlFlow<Error, KeyLifecycleTransitionReceipt>, StoreFailure> {
        let org = &self.organization;
        let rows = tx.read(genesis_query(org)).await?;
        let Some(GenesisState::Staged(kid)) = decode_genesis(org, &rows.rows)? else {
            return Ok(Break(Error::NoActiveSigningKey));
        };
        let keys = tx
            .read(Statement {
                sql: SELECT_KEY_META_SQL,
                args: vec![
                    SqlValue::Text(kid.clone()),
                    SqlValue::Text(org.as_str().to_owned()),
                ],
            })
            .await?;
        let Some(row) = keys.rows.first() else {
            return Ok(Break(Error::KeyNotFound { kid }));
        };
        if decode_text_col(row.get(2), "key_purpose")? != TICKET_KEY_PURPOSE
            || decode_text_col(row.get(3), "algorithm")? != TICKET_KEY_ALGORITHM
        {
            return Err(corrupt("ticket_signing_keys.key_purpose"));
        }
        let meta = decode_key_meta_row(row)?;
        if meta.lifecycle != TicketKeyLifecycle::Staged {
            return Ok(Break(Error::InvalidLifecycleTransition {
                kid,
                lifecycle: meta.lifecycle,
            }));
        }
        let now = self.clock.now().unix_millis();
        let earliest = meta.staged_at_ms.saturating_add(STAGE_INTERVAL_MS);
        if now < earliest {
            return Ok(Break(Error::StageIntervalNotElapsed {
                kid,
                now_ms: now,
                earliest_activate_at_ms: earliest,
            }));
        }
        if !tx
            .read(Statement {
                sql: SELECT_ACTIVE_KEY_ID_SQL,
                args: purpose_args(org).into(),
            })
            .await?
            .rows
            .is_empty()
        {
            return Ok(Break(Error::IssuanceConflict));
        }
        let stamp = format_rfc3339_millis(now)?;
        let mut args = vec![
            sql_i64_checked(now, "activated_at_ms")?,
            SqlValue::Text(stamp.clone()),
            SqlValue::Text(kid.clone()),
        ];
        args.extend(purpose_args(org));
        args.push(sql_i64_checked(now, "now_ms")?);
        args.push(sql_i64_checked(STAGE_INTERVAL_MS, "stage_interval_ms")?);
        args.extend(purpose_args(org));
        let activation = exactly_one(UPDATE_ACTIVATE_STAGED_SQL, args);
        let event = append_revocation_log_statement(
            &self.event_id,
            &CentralRevocationEvent::TicketKeyActivated { kid: kid.clone() },
            &stamp,
            false,
        )?;
        let provenance = exactly_one(
            MARK_ACTIVATED,
            vec![
                SqlValue::Text(stamp),
                SqlValue::Text(org.as_str().to_owned()),
                SqlValue::Text(kid.clone()),
            ],
        );
        let generation = meta
            .lifecycle_generation
            .checked_add(1)
            .ok_or_else(|| corrupt("lifecycle_generation"))?;
        sql_i64_checked(generation, "lifecycle_generation")?;
        let log_seq = GenesisCommit::new(activation, event, provenance)
            .run(tx)
            .await?;
        Ok(
            log_seq.map_continue(|log_seq| KeyLifecycleTransitionReceipt {
                kid,
                lifecycle: TicketKeyLifecycle::Active,
                lifecycle_generation: generation,
                graced_previous_kid: None,
                log_seq,
            }),
        )
    }
}

/// Activates only the recorded staged genesis key, never gracing another key.
pub async fn activate_genesis_ticket_signing_key<St, C, I>(
    store: &St,
    organization: &OrganizationId,
    clock: &C,
    ids: &I,
) -> Result<KeyLifecycleTransitionReceipt, Error>
where
    St: SerializedTransactionStore,
    C: Clock + Clone + 'static,
    I: IdSource,
{
    match store
        .run_serialized(ActivateGenesis {
            organization: organization.clone(),
            clock: clock.clone(),
            event_id: ids.new_id().to_string(),
        })
        .await?
    {
        Continue(receipt) => Ok(receipt),
        Break(error) => Err(error),
    }
}

/// Called only with authorized claims. The retry always goes through normal
/// reservation, signing and guarded release, even after a concurrent activation.
pub async fn issue_workspace_capability_ticket_with_genesis<St, L, Sig, W, C, I>(
    custody: &GenesisCustody<'_, St, L, Sig, W, C, I>,
    cache: Option<&TicketKeyOwnerCache<Sig::SigningKey>>,
    claims: &TicketIssuanceClaims,
    on_revocation_feed_advanced: impl FnOnce(),
) -> Result<IssuedTicket, Error>
where
    St: SerializedTransactionStore,
    L: KekLedgerPort,
    Sig: MlDsa65Signing,
    W: Aes256GcmKeyWrap,
    C: Clock + Clone + 'static,
    I: IdSource,
{
    let store = custody.store;
    let org = custody.organization;
    let issue = || {
        issue_workspace_capability_ticket(
            store,
            cache,
            custody.signing,
            custody.key_wrap,
            custody.keks,
            org,
            claims,
            custody.clock,
            custody.ids,
        )
    };
    match issue().await {
        Err(Error::NoActiveSigningKey) => {}
        result => return result,
    }
    let state = || async { decode_genesis(org, &store.read(genesis_query(org)).await?.rows) };
    match state().await? {
        None => return Err(Error::NoActiveSigningKey),
        Some(GenesisState::Activated) => {}
        Some(GenesisState::Pending) => {
            match stage_genesis_ticket_signing_key_if_pending(custody).await? {
                GenesisStageOutcome::Staged {
                    receipt,
                    staged_at_ms,
                } => {
                    on_revocation_feed_advanced();
                    return Err(Error::StageIntervalNotElapsed {
                        kid: receipt.kid,
                        now_ms: staged_at_ms,
                        earliest_activate_at_ms: staged_at_ms.saturating_add(STAGE_INTERVAL_MS),
                    });
                }
                GenesisStageOutcome::NotPending => {
                    if state().await? != Some(GenesisState::Activated) {
                        return Err(Error::NoActiveSigningKey);
                    }
                }
            }
        }
        Some(GenesisState::Staged(_)) => {
            match activate_genesis_ticket_signing_key(store, org, custody.clock, custody.ids).await
            {
                Ok(_) => on_revocation_feed_advanced(),
                Err(Error::IssuanceConflict) => {}
                Err(Error::NoActiveSigningKey)
                    if state().await? == Some(GenesisState::Activated) => {}
                Err(error) => return Err(error),
            }
        }
    }
    issue().await
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "ticket_key_custody_genesis_test.rs"]
mod tests;
