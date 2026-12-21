//! Apply a transition and reconcile the automatic first-key provenance in the same transaction.
use super::{
    KeyId, Lifecycle, Mutation, OwnerWrite, Refusal, STAGE_INTERVAL_MS, TICKET_SKEW_MS, metadata,
};
use crate::kek_ledger::SerializedStoreTx;
use crate::ticket_key_custody::CentralRevocationEvent as Event;
use crate::ticket_key_custody_sql::{
    UPDATE_ACTIVATE_STAGED_SQL, UPDATE_GRACE_ACTIVE_SQL, UPDATE_RETIRE_KEY_SQL,
    UPDATE_REVOKE_KEY_SQL, append_revocation_log_statement, sql_i64_checked,
};
use crate::ticket_key_envelope::TICKET_KEY_PURPOSE;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use central_link_protocol::person_link_rpc::KeyCustodyUnavailableReason;
use central_storage::{GuardedStatement, RowExpectation, SqlValue, Statement, StoreFailure};
use fleet_signin::organization_change::OrganizationChangeKind as Kind;
use std::ops::ControlFlow::{self, Break, Continue};

pub(super) async fn execute(
    tx: &mut impl SerializedStoreTx,
    guard: GuardedStatement,
) -> Result<(), StoreFailure> {
    if guard.expect.admits(tx.execute(guard.statement).await?) {
        Ok(())
    } else {
        Err(StoreFailure::Unavailable)
    }
}
fn text(value: impl Into<String>) -> SqlValue {
    SqlValue::Text(value.into())
}

fn transition(sql: &'static str, args: Vec<SqlValue>) -> GuardedStatement {
    GuardedStatement {
        statement: Statement { sql, args },
        expect: RowExpectation::Exactly(1),
    }
}

fn reconcile(sql: &'static str, args: Vec<SqlValue>) -> GuardedStatement {
    GuardedStatement {
        statement: Statement { sql, args },
        expect: RowExpectation::Any,
    }
}

const ABANDON_PENDING: &str = "DELETE FROM ticket_signing_genesis_state
    WHERE singleton_slot='org' AND organization_id=? AND status='pending_stage'";
const ACTIVATE_GENESIS: &str =
    "UPDATE ticket_signing_genesis_state SET status='activated',updated_at=?
    WHERE singleton_slot='org' AND organization_id=? AND status='staged' AND genesis_kid=?";
const SUPERSEDE_GENESIS:&str="DELETE FROM ticket_signing_genesis_state
    WHERE singleton_slot='org' AND organization_id=? AND (status='pending_stage' OR (status='staged' AND genesis_kid!=?))";
const REMOVE_STAGE: &str = "DELETE FROM ticket_signing_genesis_state
    WHERE singleton_slot='org' AND organization_id=? AND status='staged' AND genesis_kid=?";

type Change = ControlFlow<Refusal, (KeyId, Kind, Option<KeyId>)>;

impl<C: Sync> OwnerWrite<C> {
    pub(super) async fn apply(
        &self,
        tx: &mut impl SerializedStoreTx,
        ms: i64,
        stamp: &str,
    ) -> Result<Change, StoreFailure> {
        let org = self.organization.as_str();
        let kid = match &self.mutation {
            Mutation::CheckPreflight | Mutation::CheckStage => {
                return Err(StoreFailure::Unavailable);
            }
            Mutation::Stage(stage) => {
                let inserted = crate::org_kek_fence::fenced_insert_ticket_key_statement(
                    &self.organization,
                    stage.kid.as_str(),
                    &stage.sealed,
                    &stage.reservation,
                    ms,
                    stamp,
                )
                .map_err(|error| match error {
                    crate::ticket_key_custody_types::OrgKekFenceError::Store { failure } => failure,
                    _ => StoreFailure::Unavailable,
                })?;
                if !inserted
                    .expect
                    .admits(tx.execute(inserted.statement).await?)
                {
                    return Ok(Break(Refusal::KeyCustodyUnavailable {
                        reason: KeyCustodyUnavailableReason::StaleKekWriter,
                    }));
                }
                let event = Event::TicketKeyStaged {
                    kid: stage.kid.to_string(),
                    public_key_b64url: URL_SAFE_NO_PAD.encode(stage.sealed.derived_public_key()),
                };
                execute(
                    tx,
                    append_revocation_log_statement(&self.event.to_string(), &event, stamp, false)?,
                )
                .await?;
                execute(tx, reconcile(ABANDON_PENDING, vec![text(org)])).await?;
                return Ok(Continue((
                    stage.kid.clone(),
                    Kind::TicketSigningKeyStaged,
                    None,
                )));
            }
            Mutation::Activate(id) | Mutation::Retire(id) | Mutation::Revoke(id) => id,
        };
        let Some(key) = metadata::key(tx, &self.organization, kid).await? else {
            return Ok(Break(Refusal::KeyNotFound { kid: kid.clone() }));
        };
        let invalid = || {
            Break(Refusal::InvalidTransition {
                kid: kid.clone(),
                current_lifecycle: key.lifecycle,
            })
        };
        let now = sql_i64_checked(ms, "now_ms")?;
        let args = |id: &KeyId| vec![now.clone(), text(stamp), text(id.as_str()), text(org)];
        let mut previous = None;
        let (kind, event) = match self.mutation {
            Mutation::Activate(_) => {
                let Some(earliest) = key.earliest_activate_at_ms else {
                    return Ok(invalid());
                };
                if ms < earliest.0 {
                    return Ok(Break(Refusal::StageIntervalNotElapsed {
                        kid: kid.clone(),
                        earliest_activate_at_ms: earliest,
                    }));
                }
                previous = metadata::existing(tx, &self.organization, false).await?;
                if let Some(old) = &previous {
                    let mut grace = args(old);
                    grace.push(text(TICKET_KEY_PURPOSE));
                    execute(tx, transition(UPDATE_GRACE_ACTIVE_SQL, grace)).await?;
                    execute(
                        tx,
                        append_revocation_log_statement(
                            &self.grace.to_string(),
                            &Event::TicketKeyGraced {
                                kid: old.to_string(),
                            },
                            stamp,
                            false,
                        )?,
                    )
                    .await?;
                }
                let mut activate = args(kid);
                activate.extend([
                    text(TICKET_KEY_PURPOSE),
                    now.clone(),
                    sql_i64_checked(STAGE_INTERVAL_MS, "stage_interval_ms")?,
                    text(org),
                    text(TICKET_KEY_PURPOSE),
                ]);
                execute(tx, transition(UPDATE_ACTIVATE_STAGED_SQL, activate)).await?;
                execute(
                    tx,
                    reconcile(
                        ACTIVATE_GENESIS,
                        vec![text(stamp), text(org), text(kid.as_str())],
                    ),
                )
                .await?;
                execute(
                    tx,
                    reconcile(SUPERSEDE_GENESIS, vec![text(org), text(kid.as_str())]),
                )
                .await?;
                (
                    Kind::TicketSigningKeyActivated,
                    Event::TicketKeyActivated {
                        kid: kid.to_string(),
                    },
                )
            }
            Mutation::Retire(_) => {
                if matches!(key.lifecycle, Lifecycle::Retired | Lifecycle::Revoked) {
                    return Ok(invalid());
                }
                if let Some(earliest) = key.earliest_retire_at_ms
                    && ms < earliest.0
                {
                    return Ok(Break(Refusal::RetireWindowNotElapsed {
                        kid: kid.clone(),
                        earliest_retire_at_ms: earliest,
                    }));
                }
                let mut retire = args(kid);
                retire.extend([
                    now.clone(),
                    sql_i64_checked(TICKET_SKEW_MS, "ticket_skew_ms")?,
                ]);
                execute(tx, transition(UPDATE_RETIRE_KEY_SQL, retire)).await?;
                execute(
                    tx,
                    reconcile(REMOVE_STAGE, vec![text(org), text(kid.as_str())]),
                )
                .await?;
                (
                    Kind::TicketSigningKeyRetired,
                    Event::TicketKeyRetired {
                        kid: kid.to_string(),
                    },
                )
            }
            Mutation::Revoke(_) => {
                if key.lifecycle == Lifecycle::Revoked {
                    return Ok(invalid());
                }
                execute(tx, transition(UPDATE_REVOKE_KEY_SQL, args(kid))).await?;
                execute(
                    tx,
                    reconcile(REMOVE_STAGE, vec![text(org), text(kid.as_str())]),
                )
                .await?;
                (
                    Kind::TicketSigningKeyRevoked,
                    Event::TicketKeyRevoked {
                        kid: kid.to_string(),
                    },
                )
            }
            Mutation::CheckPreflight | Mutation::CheckStage | Mutation::Stage(_) => {
                return Err(StoreFailure::Unavailable);
            }
        };
        execute(
            tx,
            append_revocation_log_statement(&self.event.to_string(), &event, stamp, false)?,
        )
        .await?;
        Ok(Continue((kid.clone(), kind, previous)))
    }
}
