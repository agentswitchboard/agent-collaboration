use super::{
    person_link_edges::with_host,
    support::{A, Result},
    ticket_authority_edges::kek_document,
};
use collaboration_central_conformance::signin_fixtures::person_link::{
    PersonLinkEdgeHost,
    owner_races::{self, ActivationOrder},
};
#[tokio::test]
async fn native_owner_keys_lifecycle() -> Result {
    with_host(async |host| {
        host.stamp_organization().await?;
        host.inner.host.install_ticket_key_document(kek_document()?);
        collaboration_central_conformance::signin_fixtures::person_link::owner_keys::lifecycle(
            host,
            async || Ok(()),
        )
        .await
    })
    .await
}

#[tokio::test]
async fn native_owner_keys_lost_answer() -> Result {
    with_host(async |host| {
        host.stamp_organization().await?;
        host.inner.host.install_ticket_key_document(kek_document()?);
        collaboration_central_conformance::signin_fixtures::person_link::owner_keys::lost_answer(
            host,
            async || {
                host.inner
                    .runtime(A)
                    .await?
                    .runtime()
                    .statement_host()
                    .lose_next_serialized_answer();
                Ok(())
            },
        )
        .await
    })
    .await
}

#[tokio::test]
async fn native_owner_keys_activation_owner_first() -> Result<()> {
    with_host(async |host| {
        host.inner.host.install_ticket_key_document(kek_document()?);
        host.stamp_organization().await?;
        owner_races::activation(host, ActivationOrder::OwnerFirst).await
    })
    .await
}

#[tokio::test]
async fn native_owner_keys_activation_genesis_first() -> Result<()> {
    with_host(async |host| {
        host.inner.host.install_ticket_key_document(kek_document()?);
        host.stamp_organization().await?;
        owner_races::activation(host, ActivationOrder::GenesisFirst).await
    })
    .await
}

#[tokio::test]
async fn native_owner_keys_activation_concurrent() -> Result<()> {
    with_host(async |host| {
        host.inner.host.install_ticket_key_document(kek_document()?);
        host.stamp_organization().await?;
        owner_races::activation(host, ActivationOrder::Concurrent).await
    })
    .await
}

#[tokio::test]
async fn native_owner_keys_pending_stage() -> Result<()> {
    with_host(async |host| {
        host.stamp_organization().await?;
        host.inner.host.install_ticket_key_document(kek_document()?);
        owner_races::pending_stage(host).await
    })
    .await
}

#[tokio::test]
async fn native_owner_keys_recheck_each_floor_after_admission() -> Result {
    for sql in [
        "UPDATE signin_authorization_floors SET minimum_revision=minimum_revision+1",
        "UPDATE signin_person_authorization_floors SET minimum_revision=minimum_revision+1",
    ] {
        let f = fixture(1).await?;
        let answer = invoke(&f, 0, write(f.clock_time(), "stage", None)?).await?;
        let revoke = write(
            f.clock_time(),
            "revoke",
            Some(
                answer
                    .pointer("/key/kid")
                    .and_then(serde_json::Value::as_str)
                    .ok_or("no kid")?,
            ),
        )?;
        let runtime = f.runtime(A).await?;
        let mut held = runtime
            .runtime()
            .pause_points()
            .hold_central(fleet_runtime::PausePoint::AfterSignInSample);
        let bump = async {
            held.until_held().await;
            let result = f.apply(A, sql, vec![]).await;
            held.release();
            result
        };
        let (answer, ()) = tokio::try_join!(invoke(&f, 0, revoke), bump)?;
        if answer != "reconnect"
            || f.rows(A, "SELECT lifecycle FROM ticket_signing_keys", vec![])
                .await?
                != vec![vec![super::support::text("staged")]]
        {
            return Err(format!("stale floor allowed revoke: {answer}").into());
        }
        f.close().await?;
    }
    Ok(())
}

use super::owner_keys_pbt::{fixture, invoke};
use super::ticket_genesis::{NativePorts, claims};
use central_storage::{BatchOutcome, ReadOutcome, Statement, StatementBatch, StoreFailure};
use collaboration_central_conformance::signin_fixtures::person_link::owner_keys::write;
use collaboration_central_core::{
    kek_ledger::{SerializedTransactionStore, SerializedTxWork, StatementStore},
    ticket_key_custody::{
        GenesisCustody, GenesisStageOutcome, issue_workspace_capability_ticket_with_genesis,
        stage_genesis_ticket_signing_key_if_pending, stage_ticket_signing_key,
    },
};
use collaboration_central_tokio::ObjectStorage;
use std::{
    ops::ControlFlow,
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};
use tokio::sync::Notify;

// The second transaction follows either CheckPending or the failed active-key
// reservation and provenance read. Hold it outside the store's write gate.
struct HoldSecondTransaction<'a> {
    store: &'a ObjectStorage,
    count: AtomicUsize,
    waiting: Notify,
    released: Notify,
}
impl StatementStore for HoldSecondTransaction<'_> {
    async fn read(&self, statement: Statement) -> std::result::Result<ReadOutcome, StoreFailure> {
        self.store.read(statement).await
    }
    async fn run_batch(
        &self,
        batch: StatementBatch,
    ) -> std::result::Result<BatchOutcome, StoreFailure> {
        self.store.run_batch(batch).await
    }
}
impl SerializedTransactionStore for HoldSecondTransaction<'_> {
    async fn run_serialized<T: Send + 'static, E: Send + 'static, W: SerializedTxWork<T, E>>(
        &self,
        work: W,
    ) -> std::result::Result<ControlFlow<E, T>, StoreFailure> {
        if self.count.fetch_add(1, Ordering::SeqCst) == 1 {
            self.waiting.notify_one();
            self.released.notified().await;
        }
        self.store.run_serialized(work).await
    }
}

#[tokio::test]
async fn native_owner_keys_win_between_genesis_read_and_commit() -> Result {
    for activate in [false, true] {
        let f = fixture(if activate { 2 } else { 1 }).await?;
        let ports = NativePorts::open(&f).await?;
        let c = ports.custody();
        let owner = if activate {
            let other = stage_ticket_signing_key(
                c.store,
                c.ledger,
                c.signing,
                c.key_wrap,
                c.keks,
                c.organization,
                c.clock,
                c.ids,
            )
            .await?;
            f.clock.advance(Duration::from_secs(600)).await?;
            write(f.clock_time(), "activate", Some(&other.kid))?
        } else {
            write(f.clock_time(), "stage", None)?
        };
        let gate = HoldSecondTransaction {
            store: c.store,
            count: AtomicUsize::new(0),
            waiting: Notify::new(),
            released: Notify::new(),
        };
        let held = GenesisCustody {
            store: &gate,
            ledger: c.ledger,
            signing: c.signing,
            key_wrap: c.key_wrap,
            keks: c.keks,
            organization: c.organization,
            clock: c.clock,
            ids: c.ids,
        };
        let owner_turn = async {
            gate.waiting.notified().await;
            let answer = invoke(&f, 0, owner).await;
            gate.released.notify_one();
            answer
        };
        if activate {
            let authorized = claims(c.clock)?;
            let issuance =
                issue_workspace_capability_ticket_with_genesis(&held, None, &authorized, || {});
            let (answer, issued) = tokio::join!(owner_turn, issuance);
            let answer = answer?;
            if answer.get("result") != Some(&serde_json::json!("activated"))
                || answer.pointer("/key/kid") != Some(&serde_json::json!(issued?.kid))
            {
                return Err("lost genesis activation did not issue with the owner key".into());
            }
        } else {
            let (answer, stage) = tokio::join!(
                owner_turn,
                stage_genesis_ticket_signing_key_if_pending(&held)
            );
            if answer?.get("result") != Some(&serde_json::json!("staged"))
                || !matches!(stage?, GenesisStageOutcome::NotPending)
            {
                return Err("lost genesis stage must report NotPending".into());
            }
        }
        if !f
            .rows(A, "SELECT status FROM ticket_signing_genesis_state", vec![])
            .await?
            .is_empty()
        {
            return Err("owner commit left unactivated genesis provenance".into());
        }
        f.close().await?;
    }
    Ok(())
}

#[tokio::test]
async fn native_owner_keys_without_keks_list_and_check_step_up_before_sealing() -> Result {
    use super::support::{Fixture, signed};
    let f = Fixture::new().await?;
    let stamp = signed::stamp(A, signed::NOW_SECONDS)?;
    if f.provision(A, &stamp).await?.status != 200 {
        return Err("stamp not accepted".into());
    }
    signed::person_link::install_floors(A, &async |path, body, _| {
        let response = f.post(path, body).await?;
        Ok((response.status, response.body))
    })
    .await?;
    let list = invoke(&f, 61, serde_json::json!({"operation":"list"})).await?;
    let stage = write(f.clock_time(), "stage", None)?;
    let expired = invoke(&f, 61, stage.clone()).await?;
    let missing = invoke(&f, 0, stage).await?;
    if list.get("keys") != Some(&serde_json::json!([]))
        || expired.pointer("/reason/kind") != Some(&serde_json::json!("freshPasskeyRequired"))
        || missing.get("reason")
            != Some(&serde_json::json!({"kind":"keyCustodyUnavailable","reason":"kekUnavailable"}))
    {
        return Err(format!("unexpected KEK outage: {list} {expired} {missing}").into());
    }
    f.close().await
}
