//! Owner writes share the serialized custody gate with genesis and ticket issuance.
mod metadata;
mod transitions;

use crate::kek_ledger::{
    KekLedgerPort, KekReservation, SerializedStoreTx, SerializedTransactionStore, SerializedTxWork,
    format_rfc3339_millis,
};
use crate::organization_request_replay::{Retained, cutoff, retention_statements};
use crate::ticket_key_custody::{
    GenesisCustody, STAGE_INTERVAL_MS, TICKET_SKEW_MS, TicketKeyCustodyError as Error,
    TicketKeyOwnerCache,
};
use crate::ticket_key_envelope::{EnvelopeCustodyError, SealedSigningSeed, seal_signing_seed};
use central_link_protocol::person_link_rpc::{
    OrganizationTicketSigningKeysRefusal as Refusal, OrganizationTicketSigningKeysReply as Reply,
    TicketSigningKeyId as KeyId, TicketSigningKeyLifecycleWire as Lifecycle,
    TicketSigningKeySummary as Summary,
};
use central_storage::{GuardedStatement, SqlValue, Statement, StoreFailure};
use fleet_identity_protocol::OrganizationId;
use fleet_runtime_ports::{
    Aes256GcmKeyWrap, Clock, IdSource, MlDsa65Signing, MlDsa65SigningKey,
    stored_values::{json, string},
    workspace_decode_error::corrupt,
};
use fleet_signin::{
    FleetPermission,
    authorization_floor_store::{organization_guard, person_guard},
    organization_change::{self, OrganizationChangeOrigin, OrganizationChangeRecord},
    person_proof::{
        OrganizationFloor, PersonFloor, TICKET_KEY_LIFECYCLE_FRESH_PASSKEY_WINDOW_SECONDS as WINDOW,
    },
};
use fleet_workspace_access::ActorIdentityPlan;
pub use metadata::list_ticket_signing_keys;
use std::{
    ops::ControlFlow::{self, Break, Continue},
    sync::Arc,
};
use uuid::Uuid;
use workspace_ids::{ActorIdentityId, PersonId, RequestId};
use workspace_model::Timestamp;

/// D174 uses the existing owner-only witness to preserve the stamped policy digest.
pub(crate) const TICKET_KEY_CUSTODY_PERMISSION: FleetPermission = FleetPermission::JoinAnyWorkspace;

/// Constructed only by the admitted Web route. The host passes this through unchanged.
pub struct OwnerKeyCallContext {
    pub(crate) organization_floor: OrganizationFloor,
    pub(crate) person_floor: PersonFloor,
    pub(crate) actor_person_id: PersonId,
    pub(crate) actor_plan: ActorIdentityPlan,
    pub(crate) operation_id: RequestId,
    pub(crate) payload_digest: String,
    pub(crate) fresh_passkey_verified: bool,
    pub(crate) factor_ms: Option<i64>,
    pub(crate) valid_until_ms: i64,
}

pub enum OwnerKeyOutcome {
    Replied(Box<Reply>),
    FloorStale,
}
pub type OwnerKeyResult = Result<OwnerKeyOutcome, Error>;

impl OwnerKeyOutcome {
    pub fn replied(reply: Reply) -> Self {
        Self::Replied(Box::new(reply))
    }
    fn refused(reason: Refusal) -> Self {
        Self::replied(Reply::Refused { reason })
    }
}

/// A replayed success may also need to wake a feed after a lost acknowledgement.
pub fn should_wake_feed(result: &OwnerKeyResult) -> bool {
    match result {
        Err(_) => true,
        Ok(OwnerKeyOutcome::FloorStale) => false,
        Ok(OwnerKeyOutcome::Replied(reply)) => matches!(
            reply.as_ref(),
            Reply::Staged { .. }
                | Reply::Activated { .. }
                | Reply::Retired { .. }
                | Reply::Revoked { .. }
        ),
    }
}

struct Stage {
    kid: KeyId,
    sealed: SealedSigningSeed,
    reservation: KekReservation,
}
enum Mutation {
    CheckPreflight,
    CheckStage,
    Stage(Box<Stage>),
    Activate(KeyId),
    Retire(KeyId),
    Revoke(KeyId),
}

struct OwnerWrite<C> {
    organization: OrganizationId,
    context: Arc<OwnerKeyCallContext>,
    mutation: Mutation,
    clock: C,
    event: Uuid,
    grace: Uuid,
    audit: Uuid,
}

impl OwnerKeyCallContext {
    // Another first action by the same person may have installed the mapping
    // while this request was reserving a seal. Its actor owns any retained answer.
    async fn actor(
        &self,
        tx: &mut impl SerializedStoreTx,
    ) -> Result<(&[GuardedStatement], ActorIdentityId), StoreFailure> {
        let plan = &self.actor_plan;
        if plan.statements.is_empty() {
            return Ok((&[], plan.actor.clone()));
        }
        let rows = tx
            .read(Statement {
                sql: "SELECT p.actor_id, a.actor_kind FROM actor_persons p
                  LEFT JOIN actor_identities a ON a.actor_id=p.actor_id WHERE p.person_id=?",
                args: vec![SqlValue::Text(self.actor_person_id.to_string())],
            })
            .await?;
        match rows.rows.as_slice() {
            [] => Ok((&plan.statements, plan.actor.clone())),
            [row] if string(&rows, row, "actor_kind")? == "person" => Ok((
                &[],
                string(&rows, row, "actor_id")?
                    .parse()
                    .map_err(|_| corrupt("actor_persons.actor_id"))?,
            )),
            _ => Err(corrupt("actor_identities.actor_kind")),
        }
    }

    async fn lookup(
        &self,
        tx: &mut impl SerializedStoreTx,
        actor: &ActorIdentityId,
        now: Timestamp,
    ) -> Result<Retained<Reply>, StoreFailure> {
        let rows = tx
            .read(fleet_request_log::lookup_organization_request(
                &self.operation_id,
                &cutoff(now),
            ))
            .await?;
        let Some(retained) = fleet_request_log::decode_organization_request(&rows)? else {
            return Ok(Retained::Absent);
        };
        if &retained.caller != actor || retained.content_digest != self.payload_digest {
            return Ok(Retained::Conflict);
        }
        json(&retained.answer, "runtime_request_log.answer").map(Retained::Same)
    }

    async fn current(
        &self,
        tx: &mut impl SerializedStoreTx,
        org: &OrganizationId,
        now: i64,
    ) -> Result<bool, StoreFailure> {
        if now >= self.valid_until_ms {
            return Ok(false);
        }
        for guard in [
            organization_guard(org.as_str(), &self.organization_floor)?,
            person_guard(
                org.as_str(),
                self.actor_person_id.as_str(),
                &self.person_floor,
            )?,
        ] {
            if !guard.expect.admits(tx.execute(guard.statement).await?) {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

type Decision = ControlFlow<OwnerKeyOutcome, Option<Reply>>;

impl<C: Clock + 'static> SerializedTxWork<Option<Reply>, OwnerKeyOutcome> for OwnerWrite<C> {
    async fn run<Tx: SerializedStoreTx>(self, tx: &mut Tx) -> Result<Decision, StoreFailure> {
        let ctx = &self.context;
        let org = &self.organization;
        let ms = self.clock.now().unix_millis();
        let now = Timestamp::from_timestamp_millis(ms).ok_or(StoreFailure::Unavailable)?;
        let (actor_inserts, actor) = ctx.actor(tx).await?;
        let retained = ctx.lookup(tx, &actor, now).await?;
        // Even a replay must not disclose a previous answer after a floor moved.
        if !ctx.current(tx, org, ms).await? {
            return Ok(Break(OwnerKeyOutcome::FloorStale));
        }
        match retained {
            Retained::Same(answer) => return Ok(Break(OwnerKeyOutcome::replied(answer))),
            Retained::Conflict => {
                return Ok(Break(OwnerKeyOutcome::refused(
                    Refusal::OperationConflict {},
                )));
            }
            Retained::Absent => {}
        }
        if !ctx.fresh_passkey_verified
            || !ctx
                .factor_ms
                .and_then(|at| ms.checked_sub(at))
                .is_some_and(|age| (0..=i64::from(WINDOW) * 1000).contains(&age))
        {
            return Ok(Break(OwnerKeyOutcome::refused(
                Refusal::FreshPasskeyRequired {
                    within_seconds: WINDOW,
                },
            )));
        }
        if matches!(self.mutation, Mutation::CheckPreflight) {
            return Ok(Continue(None));
        }
        if matches!(self.mutation, Mutation::CheckStage | Mutation::Stage(_)) {
            if let Some(kid) = metadata::existing(tx, org, true).await? {
                return Ok(Break(OwnerKeyOutcome::refused(
                    Refusal::StagedKeyAlreadyExists { kid },
                )));
            }
            if matches!(self.mutation, Mutation::CheckStage) {
                return Ok(Continue(None));
            }
        }

        let stamp = format_rfc3339_millis(ms)?;
        let (kid, kind, previous) = match self.apply(tx, ms, &stamp).await? {
            Break(reason) => return Ok(Break(OwnerKeyOutcome::refused(reason))),
            Continue(change) => change,
        };
        let key = metadata::key(tx, org, &kid)
            .await?
            .ok_or_else(|| corrupt("ticket_signing_keys.id"))?;
        let answer = match self.mutation {
            Mutation::Stage(_) => Reply::Staged { key },
            Mutation::Activate(_) => Reply::Activated {
                key,
                graced_previous_kid: previous,
            },
            Mutation::Retire(_) => Reply::Retired { key },
            Mutation::Revoke(_) => Reply::Revoked { key },
            Mutation::CheckPreflight | Mutation::CheckStage => {
                return Err(StoreFailure::Unavailable);
            }
        };
        let audit = organization_change::insert(&OrganizationChangeRecord {
            id: self.audit,
            request_id: ctx.operation_id.to_string().try_into()?,
            kind,
            origin: OrganizationChangeOrigin::Person {
                person_id: ctx.actor_person_id.to_string(),
                permission_checked: TICKET_KEY_CUSTODY_PERMISSION.as_str().to_owned(),
            },
            target_id: kid.into(),
            created_at_millis: metadata::millis(ms)?,
        })?;
        for statement in actor_inserts
            .iter()
            .cloned()
            .chain([audit])
            .chain(retention_statements(
                &ctx.operation_id,
                &actor,
                &ctx.payload_digest,
                &answer,
                now,
            )?)
        {
            transitions::execute(tx, statement).await?;
        }
        Ok(Continue(Some(answer)))
    }
}

async fn commit<C: Clock + Clone + 'static>(
    store: &impl SerializedTransactionStore,
    org: &OrganizationId,
    ctx: Arc<OwnerKeyCallContext>,
    mutation: Mutation,
    clock: &C,
    ids: &impl IdSource,
) -> Result<Option<OwnerKeyOutcome>, Error> {
    let work = OwnerWrite {
        organization: org.clone(),
        context: ctx,
        mutation,
        clock: clock.clone(),
        event: ids.new_id(),
        grace: ids.new_id(),
        audit: ids.new_id(),
    };
    Ok(match store.run_serialized(work).await? {
        Break(answer) => Some(answer),
        Continue(reply) => reply.map(OwnerKeyOutcome::replied),
    })
}

/// Only a fresh operation that passed replay, floor and staged-key checks needs a KEK.
/// Final commit repeats the checks after the asynchronous ledger and crypto work.
pub struct PendingOwnerStage(Arc<OwnerKeyCallContext>);

pub async fn prepare_owner_stage<C: Clock + Clone + 'static>(
    store: &impl SerializedTransactionStore,
    org: &OrganizationId,
    ctx: OwnerKeyCallContext,
    clock: &C,
    ids: &impl IdSource,
) -> Result<ControlFlow<OwnerKeyOutcome, PendingOwnerStage>, Error> {
    let ctx = Arc::new(ctx);
    Ok(
        match commit(store, org, ctx.clone(), Mutation::CheckStage, clock, ids).await? {
            Some(outcome) => Break(outcome),
            None => Continue(PendingOwnerStage(ctx)),
        },
    )
}

pub async fn owner_stage_ticket_signing_key<St, L, Sig, W, C, I>(
    custody: &GenesisCustody<'_, St, L, Sig, W, C, I>,
    pending: PendingOwnerStage,
) -> OwnerKeyResult
where
    St: SerializedTransactionStore,
    L: KekLedgerPort,
    Sig: MlDsa65Signing,
    W: Aes256GcmKeyWrap,
    C: Clock + Clone + 'static,
    I: IdSource,
{
    let reservation = custody
        .ledger
        .reserve(custody.keks.write_generation())
        .await?;
    let kid = custody.ids.new_id().to_string();
    let seed = custody
        .signing
        .generate_ml_dsa_65_seed()
        .map_err(|_| Error::Custody {
            kid: kid.clone(),
            error: EnvelopeCustodyError::CryptoFailure,
        })?;
    let sealed = seal_signing_seed(
        custody.signing,
        custody.key_wrap,
        custody.keks,
        custody.organization,
        &kid,
        &seed,
    )
    .await
    .map_err(|error| Error::Custody {
        kid: kid.clone(),
        error,
    })?;
    drop(seed);
    let kid = kid
        .try_into()
        .map_err(|_| corrupt("ticket_signing_keys.id"))?;
    commit(
        custody.store,
        custody.organization,
        pending.0,
        Mutation::Stage(Box::new(Stage {
            kid,
            sealed,
            reservation,
        })),
        custody.clock,
        custody.ids,
    )
    .await?
    .ok_or(Error::TransactionRolledBack)
}

/// Check the admitted request before ledger I/O. The write repeats these
/// checks against the same context inside its own transaction.
pub async fn prepare_owner_key_mutation<C: Clock + Clone + 'static>(
    store: &impl SerializedTransactionStore,
    org: &OrganizationId,
    ctx: Arc<OwnerKeyCallContext>,
    clock: &C,
    ids: &impl IdSource,
) -> Result<ControlFlow<OwnerKeyOutcome, ()>, Error> {
    Ok(
        match commit(store, org, ctx, Mutation::CheckPreflight, clock, ids).await? {
            Some(outcome) => Break(outcome),
            None => Continue(()),
        },
    )
}

pub async fn owner_activate_ticket_signing_key<C: Clock + Clone + 'static>(
    store: &impl SerializedTransactionStore,
    org: &OrganizationId,
    ctx: Arc<OwnerKeyCallContext>,
    kid: KeyId,
    clock: &C,
    ids: &impl IdSource,
) -> OwnerKeyResult {
    commit(store, org, ctx, Mutation::Activate(kid), clock, ids)
        .await?
        .ok_or(Error::TransactionRolledBack)
}

pub async fn owner_retire_ticket_signing_key<C: Clock + Clone + 'static, K: MlDsa65SigningKey>(
    store: &impl SerializedTransactionStore,
    org: &OrganizationId,
    ctx: Arc<OwnerKeyCallContext>,
    kid: KeyId,
    clock: &C,
    ids: &impl IdSource,
    cache: &TicketKeyOwnerCache<K>,
) -> OwnerKeyResult {
    let result = commit(store, org, ctx, Mutation::Retire(kid.clone()), clock, ids).await;
    if result.is_err()
        || matches!(&result, Ok(Some(OwnerKeyOutcome::Replied(reply))) if matches!(reply.as_ref(), Reply::Retired { .. }))
    {
        cache.evict(kid.as_str());
    }
    result?.ok_or(Error::TransactionRolledBack)
}

pub async fn owner_revoke_ticket_signing_key<C: Clock + Clone + 'static, K: MlDsa65SigningKey>(
    store: &impl SerializedTransactionStore,
    org: &OrganizationId,
    ctx: Arc<OwnerKeyCallContext>,
    kid: KeyId,
    clock: &C,
    ids: &impl IdSource,
    cache: &TicketKeyOwnerCache<K>,
) -> OwnerKeyResult {
    let result = commit(store, org, ctx, Mutation::Revoke(kid.clone()), clock, ids).await;
    if result.is_err()
        || matches!(&result, Ok(Some(OwnerKeyOutcome::Replied(reply))) if matches!(reply.as_ref(), Reply::Revoked { .. }))
    {
        cache.evict(kid.as_str());
    }
    result?.ok_or(Error::TransactionRolledBack)
}
