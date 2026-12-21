use super::person_link_edges::with_host;
use super::support::{A, Fixture, Result, signed, text};
use super::ticket_authority_edges::kek_document;
use collaboration_central_conformance::signin_fixtures::person_link::{
    GenesisScenario, PersonLinkEdgeHost, check_ticket_genesis,
};

use central_storage::{BatchOutcome, ReadOutcome, Statement, StatementBatch, StoreFailure};
use collaboration_central_core::kek_ledger::{
    KekLedgerPort, SerializedTransactionStore, SerializedTxWork, StatementStore,
};
use collaboration_central_core::ticket_key_custody::{
    GenesisCustody, GenesisStageOutcome, TicketIssuanceClaims, TicketKeyCustodyError as Error,
    TicketKeyLifecycle, TicketKeyOwnerCache, issue_workspace_capability_ticket_with_genesis,
    list_revocation_log, retire_ticket_signing_key, revoke_ticket_signing_key,
    stage_genesis_ticket_signing_key_if_pending, stage_ticket_signing_key,
};
use collaboration_central_tokio::{
    NativeMlDsa65, NativeMlDsa65SigningKey, NativeSeedKeyWrap, ObjectStorage,
};
use fleet_runtime::ClockIds;
use fleet_runtime_ports::{Clock, SyncTime};
use std::ops::ControlFlow;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use std::time::Duration;
use workspace_capability_ticket::{WorkspaceGrant, WorkspacePermissions};

async fn run_scenario(scenario: GenesisScenario) -> Result {
    with_host(async |host| {
        if scenario == GenesisScenario::Initialized {
            host.inner.host.install_ticket_key_document(kek_document()?);
        }
        host.stamp_organization().await?;
        if scenario != GenesisScenario::Initialized {
            host.inner.host.install_ticket_key_document(kek_document()?);
        }
        check_ticket_genesis(host, scenario, async || Ok(())).await
    })
    .await
}

#[tokio::test]
async fn native_genesis_snapshot_and_live_activation() -> Result {
    run_scenario(GenesisScenario::Initialized).await
}

#[tokio::test]
async fn native_genesis_replay_stages_after_kek_recovery() -> Result {
    run_scenario(GenesisScenario::RepairReplay).await
}

#[tokio::test]
async fn native_genesis_authorized_recovery_pushes_stage() -> Result {
    run_scenario(GenesisScenario::AuthorizedDemand).await
}

#[tokio::test]
async fn native_genesis_absence_survives_replay_and_demand() -> Result {
    run_scenario(GenesisScenario::WithoutProvenance).await
}

#[tokio::test]
async fn native_genesis_conflict_rolls_back_stamp_and_audit() {
    let f = Fixture::new().await.unwrap();
    f.apply(A,"INSERT INTO ticket_signing_genesis_state VALUES (?, 'org', ?, 'pending_stage', NULL, 't', 't')",vec![text(A),text(A)]).await.unwrap();
    let stamp = signed::stamp(A, signed::NOW_SECONDS).unwrap();
    let response = f.provision(A, &stamp).await.unwrap();
    assert_ne!(response.status, 200);
    assert_eq!(f.snapshot().await.unwrap(), (vec![], vec![]));
    f.close().await.unwrap();
}

#[tokio::test]
async fn native_genesis_replace_neither_stages_nor_recreates_provenance() {
    let f = Fixture::new().await.unwrap();
    let stamp = signed::stamp(A, signed::NOW_SECONDS).unwrap();
    assert_eq!(f.provision(A, &stamp).await.unwrap().status, 200);
    let query = "SELECT singleton_slot,organization_id,status,genesis_kid FROM ticket_signing_genesis_state";
    let before = f.rows(A, query, vec![]).await.unwrap();
    assert_eq!(
        before,
        vec![vec![
            text("org"),
            text(A),
            text("pending_stage"),
            central_storage::SqlValue::Null
        ]]
    );
    f.host.install_ticket_key_document(kek_document().unwrap());
    let renew = signed::renewal(A, &stamp, signed::NOW_SECONDS, 10).unwrap();
    assert_eq!(f.provision(A, &renew).await.unwrap().status, 200);
    assert_eq!(f.rows(A, query, vec![]).await.unwrap(), before);
    f.apply(A, "DELETE FROM ticket_signing_genesis_state", vec![])
        .await
        .unwrap();
    let next = signed::renewal(A, &renew, signed::NOW_SECONDS, 20).unwrap();
    assert_eq!(f.provision(A, &next).await.unwrap().status, 200);
    assert!(f.rows(A, query, vec![]).await.unwrap().is_empty());
    assert!(
        f.rows(A, "SELECT id FROM ticket_signing_keys", vec![])
            .await
            .unwrap()
            .is_empty()
    );
    f.close().await.unwrap();
}

#[derive(Clone)]
pub(super) struct RequestClock(Arc<dyn Clock>);
impl Clock for RequestClock {
    fn now(&self) -> SyncTime {
        self.0.now()
    }
}

pub(super) fn claims(clock: &RequestClock) -> Result<TicketIssuanceClaims> {
    let issued_at_ms = u64::try_from(clock.now().unix_millis())?;
    Ok(TicketIssuanceClaims {
        person_id: signed::MEMBER.parse()?,
        machine_id: super::support::INSTALLATION.parse()?,
        issued_at_ms,
        expires_at_ms: issued_at_ms + 300_000,
        organization_revision: 3,
        person_revision: 1,
        grants: vec![WorkspaceGrant {
            workspace_id: super::support::WORKSPACE.parse()?,
            permissions: WorkspacePermissions::Read,
            workspace_auth_epoch: 1,
            allowance_generation: 1,
        }],
    })
}

// Both contenders must have missed the active key and read staged provenance
// before either may enter its activation transaction.
struct ConcurrentReads<'a> {
    store: &'a ObjectStorage,
    reads: AtomicUsize,
    rendezvous: tokio::sync::Barrier,
}

impl StatementStore for ConcurrentReads<'_> {
    async fn read(&self, statement: Statement) -> std::result::Result<ReadOutcome, StoreFailure> {
        let read = self.store.read(statement).await?;
        if self.reads.fetch_add(1, Ordering::SeqCst) < 2 {
            self.rendezvous.wait().await;
        }
        Ok(read)
    }
    async fn run_batch(
        &self,
        batch: StatementBatch,
    ) -> std::result::Result<BatchOutcome, StoreFailure> {
        self.store.run_batch(batch).await
    }
}

impl SerializedTransactionStore for ConcurrentReads<'_> {
    async fn run_serialized<T: Send + 'static, E: Send + 'static, W: SerializedTxWork<T, E>>(
        &self,
        work: W,
    ) -> std::result::Result<ControlFlow<E, T>, StoreFailure> {
        self.store.run_serialized(work).await
    }
}

pub(super) struct NativePorts {
    runtime: Arc<super::support::Runtime>,
    ledger: Arc<collaboration_central_tokio::NativeFleetRegistry>,
    keks: collaboration_central_core::ticket_key_envelope::KekDocument,
    clock: RequestClock,
    ids: ClockIds<RequestClock>,
}

impl NativePorts {
    pub(super) async fn open(fixture: &Fixture) -> Result<Self> {
        let runtime = fixture.runtime(A).await?;
        let clock = RequestClock(runtime.runtime().shared_clock());
        Ok(Self {
            runtime,
            ledger: fixture.host.fixture_fleet_registry(),
            keks: kek_document()?,
            ids: ClockIds::new(clock.clone()),
            clock,
        })
    }

    pub(super) fn custody(
        &self,
    ) -> GenesisCustody<
        '_,
        ObjectStorage,
        collaboration_central_tokio::NativeFleetRegistry,
        NativeMlDsa65,
        NativeSeedKeyWrap,
        RequestClock,
        ClockIds<RequestClock>,
    > {
        let execution = self.runtime.runtime();
        GenesisCustody {
            store: execution.statement_host(),
            ledger: self.ledger.as_ref(),
            signing: &NativeMlDsa65,
            key_wrap: &NativeSeedKeyWrap,
            keks: &self.keks,
            organization: execution.organization(),
            clock: &self.clock,
            ids: &self.ids,
        }
    }
}

#[tokio::test]
async fn genesis_racing_issuers_commit_one_activation_then_revocation_is_terminal() {
    let f = Fixture::new().await.unwrap();
    f.ready().await.unwrap();
    let ports = NativePorts::open(&f).await.unwrap();
    let custody = ports.custody();
    let wakes = AtomicUsize::new(0);
    let wake = || {
        wakes.fetch_add(1, Ordering::SeqCst);
    };
    let first = issue_workspace_capability_ticket_with_genesis(
        &custody,
        None,
        &claims(custody.clock).unwrap(),
        wake,
    )
    .await;
    let start = signed::NOW_SECONDS * 1000;
    let Err(Error::StageIntervalNotElapsed {
        kid,
        now_ms,
        earliest_activate_at_ms,
    }) = first
    else {
        panic!("expected a staged key");
    };
    assert_eq!((now_ms, earliest_activate_at_ms), (start, start + 600_000));
    assert_eq!(wakes.load(Ordering::SeqCst), 1);
    f.clock
        .advance(Duration::from_millis(599_999))
        .await
        .unwrap();
    assert!(
        matches!(issue_workspace_capability_ticket_with_genesis(&custody,None,&claims(custody.clock).unwrap(),wake).await,
        Err(Error::StageIntervalNotElapsed {now_ms,..}) if now_ms == start+599_999)
    );
    f.clock.advance(Duration::from_millis(1)).await.unwrap();
    let before = list_revocation_log(custody.store).await.unwrap();
    f.apply(A, "CREATE TRIGGER reject_activation BEFORE UPDATE ON ticket_signing_genesis_state BEGIN SELECT RAISE(IGNORE); END", vec![]).await.unwrap();
    let rejected = issue_workspace_capability_ticket_with_genesis(
        &custody,
        None,
        &claims(custody.clock).unwrap(),
        wake,
    )
    .await;
    assert!(matches!(rejected, Err(Error::TransactionRolledBack)));
    assert_eq!(wakes.load(Ordering::SeqCst), 1);
    assert_eq!(list_revocation_log(custody.store).await.unwrap(), before);
    let keys = f
        .rows(A, "SELECT lifecycle FROM ticket_signing_keys", vec![])
        .await
        .unwrap();
    assert_eq!(keys, [vec![text("staged")]]);
    f.apply(A, "DROP TRIGGER reject_activation", vec![])
        .await
        .unwrap();

    let contenders = ConcurrentReads {
        store: custody.store,
        reads: AtomicUsize::new(0),
        rendezvous: tokio::sync::Barrier::new(2),
    };
    let racing = GenesisCustody {
        store: &contenders,
        ledger: custody.ledger,
        signing: custody.signing,
        key_wrap: custody.key_wrap,
        keks: custody.keks,
        organization: custody.organization,
        clock: custody.clock,
        ids: custody.ids,
    };
    let current = claims(custody.clock).unwrap();
    let issue = || issue_workspace_capability_ticket_with_genesis(&racing, None, &current, wake);
    let (left, right) = tokio::join!(issue(), issue());
    assert_eq!(left.unwrap().kid, kid);
    assert_eq!(right.unwrap().kid, kid);
    assert_eq!(wakes.load(Ordering::SeqCst), 2);
    let events = f.rows(A, "SELECT event_kind FROM central_revocation_log WHERE event_kind LIKE 'ticket_key_%' ORDER BY seq", vec![]).await.unwrap();
    assert_eq!(
        events,
        [
            vec![text("ticket_key_staged")],
            vec![text("ticket_key_activated")]
        ]
    );
    revoke_ticket_signing_key(
        custody.store,
        None::<&TicketKeyOwnerCache<NativeMlDsa65SigningKey>>,
        custody.organization,
        &kid,
        custody.clock,
        custody.ids,
    )
    .await
    .unwrap();
    assert!(matches!(
        issue_workspace_capability_ticket_with_genesis(&custody, None, &current, wake).await,
        Err(Error::NoActiveSigningKey)
    ));
    assert!(matches!(
        stage_genesis_ticket_signing_key_if_pending(&custody)
            .await
            .unwrap(),
        GenesisStageOutcome::NotPending
    ));
    assert_eq!(custody.ledger.reservations_committed(1).await.unwrap(), 1);
    assert_eq!(wakes.load(Ordering::SeqCst), 2);
    f.close().await.unwrap();
}

#[tokio::test]
async fn genesis_without_stamp_or_with_manual_key_never_spends_a_reservation() {
    let f = Fixture::new().await.unwrap();
    let ports = NativePorts::open(&f).await.unwrap();
    let custody = ports.custody();
    assert!(matches!(
        issue_workspace_capability_ticket_with_genesis(
            &custody,
            None,
            &claims(custody.clock).unwrap(),
            || panic!("unexpected wake")
        )
        .await,
        Err(Error::NoActiveSigningKey)
    ));
    assert!(matches!(
        stage_genesis_ticket_signing_key_if_pending(&custody)
            .await
            .unwrap(),
        GenesisStageOutcome::NotPending
    ));
    assert_eq!(custody.ledger.reservations_committed(1).await.unwrap(), 0);
    f.ready().await.unwrap();
    stage_ticket_signing_key(
        custody.store,
        custody.ledger,
        &NativeMlDsa65,
        &NativeSeedKeyWrap,
        custody.keks,
        custody.organization,
        custody.clock,
        custody.ids,
    )
    .await
    .unwrap();
    assert!(matches!(
        stage_genesis_ticket_signing_key_if_pending(&custody)
            .await
            .unwrap(),
        GenesisStageOutcome::NotPending
    ));
    assert_eq!(custody.ledger.reservations_committed(1).await.unwrap(), 1);
    f.close().await.unwrap();
}

#[tokio::test]
async fn genesis_rolls_back_key_and_event_when_provenance_update_fails_and_never_replaces_revoked_stage()
 {
    let f = Fixture::new().await.unwrap();
    f.ready().await.unwrap();
    let ports = NativePorts::open(&f).await.unwrap();
    let custody = ports.custody();
    let before = list_revocation_log(custody.store).await.unwrap();
    f.apply(A,"CREATE TRIGGER ignore_genesis BEFORE UPDATE ON ticket_signing_genesis_state BEGIN SELECT RAISE(IGNORE); END",vec![]).await.unwrap();
    assert!(matches!(
        stage_genesis_ticket_signing_key_if_pending(&custody).await,
        Err(Error::TransactionRolledBack)
    ));
    assert_eq!(list_revocation_log(custody.store).await.unwrap(), before);
    assert!(
        f.rows(A, "SELECT id FROM ticket_signing_keys", vec![])
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(custody.ledger.reservations_committed(1).await.unwrap(), 1);
    f.apply(A, "DROP TRIGGER ignore_genesis", vec![])
        .await
        .unwrap();
    let GenesisStageOutcome::Staged { receipt, .. } =
        stage_genesis_ticket_signing_key_if_pending(&custody)
            .await
            .unwrap()
    else {
        panic!("stage did not recover");
    };
    revoke_ticket_signing_key(
        custody.store,
        None::<&TicketKeyOwnerCache<NativeMlDsa65SigningKey>>,
        custody.organization,
        &receipt.kid,
        custody.clock,
        custody.ids,
    )
    .await
    .unwrap();
    f.clock.advance(Duration::from_secs(600)).await.unwrap();
    assert!(matches!(
        issue_workspace_capability_ticket_with_genesis(
            &custody,
            None,
            &claims(custody.clock).unwrap(),
            || panic!("unexpected wake")
        )
        .await,
        Err(Error::InvalidLifecycleTransition {
            lifecycle: TicketKeyLifecycle::Revoked,
            ..
        })
    ));
    assert!(matches!(
        stage_genesis_ticket_signing_key_if_pending(&custody)
            .await
            .unwrap(),
        GenesisStageOutcome::NotPending
    ));
    assert_eq!(custody.ledger.reservations_committed(1).await.unwrap(), 2);
    f.close().await.unwrap();
}

#[tokio::test]
async fn genesis_floor_fences_a_stale_seal() {
    let f = Fixture::new().await.unwrap();
    f.ready().await.unwrap();
    let ports = NativePorts::open(&f).await.unwrap();
    let custody = ports.custody();

    collaboration_central_core::org_kek_fence::install_org_commit_floor(
        custody.store,
        2,
        custody.clock,
        custody.ids,
    )
    .await
    .unwrap();
    let stale = stage_genesis_ticket_signing_key_if_pending(&custody).await;
    assert!(matches!(
        stale,
        Err(Error::StaleKekWriter {
            reservation_generation: 1,
            org_floor_generation: 2
        })
    ));
    assert_eq!(custody.ledger.reservations_committed(1).await.unwrap(), 1);
    assert!(
        f.rows(A, "SELECT id FROM ticket_signing_keys", vec![])
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        f.rows(A, "SELECT status FROM ticket_signing_genesis_state", vec![])
            .await
            .unwrap(),
        [vec![text("pending_stage")]]
    );
    f.close().await.unwrap();
}

#[tokio::test]
async fn genesis_retirement_is_terminal() {
    let f = Fixture::new().await.unwrap();
    f.ready().await.unwrap();
    let ports = NativePorts::open(&f).await.unwrap();
    let custody = ports.custody();

    let GenesisStageOutcome::Staged { receipt, .. } =
        stage_genesis_ticket_signing_key_if_pending(&custody)
            .await
            .unwrap()
    else {
        panic!("missing stage")
    };
    f.clock.advance(Duration::from_secs(600)).await.unwrap();
    collaboration_central_core::ticket_key_custody::activate_genesis_ticket_signing_key(
        custody.store,
        custody.organization,
        custody.clock,
        custody.ids,
    )
    .await
    .unwrap();
    retire_ticket_signing_key(
        custody.store,
        None::<&TicketKeyOwnerCache<NativeMlDsa65SigningKey>>,
        custody.organization,
        &receipt.kid,
        custody.clock,
        custody.ids,
    )
    .await
    .unwrap();
    let result = issue_workspace_capability_ticket_with_genesis(
        &custody,
        None,
        &claims(custody.clock).unwrap(),
        || panic!("unexpected wake"),
    )
    .await;
    assert!(matches!(result, Err(Error::NoActiveSigningKey)));
    assert_eq!(custody.ledger.reservations_committed(1).await.unwrap(), 1);
    f.close().await.unwrap();
}

async fn allowed_machine(f: &Fixture) -> Result<workspace_ids::MachineId> {
    let sql = "SELECT machine_id FROM login_machine_allowances";
    let rows = f.rows(A, sql, vec![]).await?;
    if let [row] = rows.as_slice()
        && let [central_storage::SqlValue::Text(id)] = row.as_slice()
    {
        return Ok(id.parse()?);
    }
    Err("expected one machine allowance".into())
}

async fn check_mature_snapshot(f: &Fixture) -> Result {
    use central_link_protocol::ticket_authority_feed::{
        PublishedKeyState, TicketAuthorityFeedFrame,
    };
    use collaboration_central_core::ticket_authority_feed::TicketAuthorityScope;

    let scope = TicketAuthorityScope::Machine {
        machine: allowed_machine(f).await?,
    };
    let sync = signed::fresh_request_id(f.clock_time())?.parse()?;
    let (_, frames) = f
        .runtime(A)
        .await?
        .open_ticket_authority_session(sync, scope)
        .await
        .map_err(|error| format!("snapshot failed: {error:?}"))?;
    let Some(TicketAuthorityFeedFrame::SyncChunk(chunk)) = frames.first() else {
        return Err("missing published snapshot".into());
    };
    let [key] = chunk.ticket_keys.as_slice() else {
        return Err("expected one published key".into());
    };
    let sql = "SELECT status, genesis_kid FROM ticket_signing_genesis_state";
    let state = f.rows(A, sql, vec![]).await?;
    if key.lifecycle != PublishedKeyState::Staged || state != [vec![text("staged"), text(&key.kid)]]
    {
        return Err("publication activated a mature staged key".into());
    }
    Ok(())
}

#[tokio::test]
async fn genesis_publication_at_the_boundary_and_warm_issuance_with_a_closed_ledger() -> Result {
    use central_link_protocol::person_link_rpc::IssueMachineCapabilityTicketResult;
    use signed::person_link::issue_machine_capability_ticket;

    with_host(async |host| {
        let f = &host.inner;
        let floor = "SELECT kek_commit_floor_generation, needs_resweep, updated_at FROM org_kek_commit_floor";
        let before = f.rows(A, floor, vec![]).await?;
        f.host.install_ticket_key_document(kek_document()?);
        host.stamp_organization().await?;
        check_ticket_genesis(host, GenesisScenario::Initialized, async || check_mature_snapshot(f).await).await?;

        let ledger = f.host.fixture_fleet_registry();
        if before.len() != 1 || ledger.reservations_committed(1).await? != 1 {
            return Err("expected one floor row and one reservation".into());
        }
        ledger.close().await;
        if ledger.write_floor().await.is_ok() {
            return Err("ledger was still readable".into());
        }
        host.advance(Duration::from_secs(1)).await?;
        let now = f.clock_time();
        let reply = issue_machine_capability_ticket(
            host.public_client(), &host.person_url(A), &signed::Person::member(A, now)?,
            now, allowed_machine(f).await?,
        ).await?;
        let IssueMachineCapabilityTicketResult::Issued { ticket } = reply else {
            return Err("warm active issuance depended on the closed ledger".into());
        };
        let sql = "SELECT genesis_kid FROM ticket_signing_genesis_state";
        if f.rows(A, floor, vec![]).await? != before || f.rows(A, sql, vec![]).await? != [vec![text(ticket.kid)]] {
            return Err("warm issuance changed the floor or signing key".into());
        }
        Ok(())
    }).await
}
