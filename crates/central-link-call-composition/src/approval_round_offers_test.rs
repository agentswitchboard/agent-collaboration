//! Exercise the socket task against the real pending activation on migrated SQLite.
use crate::{
    ApprovalAlarmPublication, ApprovalDeliveryTransport, ApprovalMacCall,
    ApprovalTransactionFailure, ApprovalTransactionFuture, ApprovalTry, CommittedApprovalApply,
    CommittedApprovalNotice, NoticeAnswer, OrganizationApprovalTransactions,
    SelectedApprovalSocket, SocketApprovalRounds,
    approval_delivery::ApprovalDelivery,
    approval_dispatch::{ApprovalLinkApplication, HolderApplied, HolderCommand, HolderReply},
    composition_test_store::{CompositionStore, CountingIds, TestLoan, organization},
};
use approval_request_protocol::RegisterRunReply;
use central_link_protocol::{
    MacCall, MacCallAddress, MacCallDeliveryKey, approval_rpc::ApprovalHolderTarget,
};
use collaboration_central_core::{LinkCallCompletion, ValidatedMachineConnection};
use fleet_identity_protocol::OrganizationId;
use fleet_rpc::CallFailure;
use fleet_runtime_ports::{Clock, SyncTime};
use futures_util::future::BoxFuture;
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::sync::{mpsc, watch};
use workspace_ids::{ApprovalGrantLeaseId, ApprovalRequestId};

const LEASE: &str = "019ac19f-aa00-7000-8000-00000000b201";
const PENDING: &str = "SELECT count(*) FROM approval_grant_lease_activations a
    JOIN approval_grant_leases l USING(approval_grant_lease_id)
    WHERE a.activation_state='pending_arm' AND l.state='pending_activation' AND l.hard_expires_at_ms=28800000";

struct CountedStore {
    store: CompositionStore,
    transactions: AtomicUsize,
    unavailable: AtomicBool,
}

impl OrganizationApprovalTransactions for CountedStore {
    type Transaction<'connection> = TestLoan;

    async fn apply_approval<Output: Send + 'static>(
        &self,
        org: OrganizationId,
        _alarm: ApprovalAlarmPublication,
        apply: impl for<'loan, 'connection> FnOnce(
            &'loan mut Self::Transaction<'connection>,
        ) -> ApprovalTransactionFuture<'loan, Output>
        + Send
        + 'static,
    ) -> Result<CommittedApprovalApply<Output>, ApprovalTransactionFailure> {
        assert_eq!(org, organization());
        self.transactions.fetch_add(1, Ordering::SeqCst);
        if self.unavailable.load(Ordering::SeqCst) {
            return Err(central_storage::StoreFailure::Unavailable.into());
        }
        let mut loan = self.store.loan().await;
        let output = apply(&mut loan)
            .await
            .map_err(ApprovalTransactionFailure::RolledBack)?;
        loan.commit().await;
        Ok(CommittedApprovalApply {
            output,
            publication_failure: None,
        })
    }
}

struct LeaseSocket {
    target: ApprovalHolderTarget,
    rounds: Arc<SocketApprovalRounds>,
    task: Mutex<Option<LinkCallCompletion>>,
    sent: Mutex<Vec<(i64, u64)>>,
    time: watch::Sender<SyncTime>,
    waits: mpsc::Sender<Duration>,
}

impl Clock for LeaseSocket {
    fn now(&self) -> SyncTime {
        *self.time.borrow()
    }
}

impl LeaseSocket {
    fn advance(&self, seconds: u64) {
        self.time
            .send_replace(self.now().after(Duration::from_secs(seconds)));
    }

    fn acknowledge(&self) {
        self.rounds.settle_activation((
            LEASE.parse::<ApprovalGrantLeaseId>().unwrap(),
            self.target.router_run.clone(),
        ));
    }
}

impl ApprovalDeliveryTransport for LeaseSocket {
    fn lease_runs(&self) -> Vec<ApprovalHolderTarget> {
        vec![self.target.clone()]
    }

    fn rounds_for(
        &self,
        _: &MacCallAddress,
        _: Option<&MacCallDeliveryKey>,
    ) -> Option<Arc<SocketApprovalRounds>> {
        Some(self.rounds.clone())
    }

    fn rounds_for_machine(
        &self,
        _: &ValidatedMachineConnection,
    ) -> Option<Arc<SocketApprovalRounds>> {
        Some(self.rounds.clone())
    }

    fn schedule_lease(&self, _: &MacCallAddress, task: LinkCallCompletion) {
        assert!(self.task.lock().unwrap().replace(task).is_none());
    }

    fn send_lease(&self, call: MacCall) -> LinkCallCompletion {
        let MacCall::ActivateApprovalLease(activation) = call else {
            panic!("expected activation")
        };
        assert_eq!(activation.target, self.target);
        assert_eq!(activation.body.approval_grant_lease_id.as_str(), LEASE);
        assert_eq!(activation.body.router_run, self.target.router_run);
        self.sent
            .lock()
            .unwrap()
            .push((self.now().unix_millis(), activation.body.remaining_ms));
        Box::pin(async {})
    }

    fn wait_for_activation_retry(&self, delay: Duration) -> LinkCallCompletion {
        let mut clock = self.time.subscribe();
        let deadline = self.now().after(delay);
        self.waits.try_send(delay).unwrap();
        Box::pin(async move {
            clock.wait_for(|now| *now >= deadline).await.unwrap();
        })
    }

    fn observe(&self, _: fleet_contracts::CentralObservation) {}
    fn wait_for_retry(&self) -> LinkCallCompletion {
        panic!("unexpected ending retry")
    }
    fn offer_notice(
        &self,
        _: CommittedApprovalNotice,
        _: ApprovalTry,
    ) -> BoxFuture<'static, Result<ApprovalMacCall<NoticeAnswer>, CallFailure>> {
        panic!("unexpected notice")
    }
    fn select(
        &self,
        _: ApprovalHolderTarget,
        _: ApprovalRequestId,
        _: ApprovalTry,
    ) -> BoxFuture<'static, Result<ApprovalMacCall<SelectedApprovalSocket>, CallFailure>> {
        panic!("unexpected ending")
    }
    fn reclaim_mac_call(&self, _: MacCallAddress, _: MacCallDeliveryKey) -> LinkCallCompletion {
        panic!("unexpected settlement")
    }
}

struct ActivationFixture {
    delivery: ApprovalDelivery<CountedStore>,
    socket: Arc<LeaseSocket>,
    machine: ValidatedMachineConnection,
    waits: mpsc::Receiver<Duration>,
}

impl ActivationFixture {
    async fn open() -> Self {
        let store = CompositionStore::open_in_memory().await;
        let machine = store.machine().await;
        let _ = store.register_session(&machine, "lease-owner", 1, 0).await;
        let (waits, observed) = mpsc::channel(1);
        let socket = Arc::new(LeaseSocket {
            target: ApprovalHolderTarget {
                organization_id: organization(),
                machine_id: machine.machine_id().clone(),
                enrollment_id: machine.enrollment_id().clone(),
                router_run: "019ac19f-aa00-7000-8000-00000000b101".parse().unwrap(),
            },
            rounds: Arc::default(),
            task: Mutex::default(),
            sent: Mutex::default(),
            time: watch::channel(SyncTime::from_unix_millis(0)).0,
            waits,
        });
        let application = ApprovalLinkApplication {
            live_changes: Arc::default(),
            transactions: Arc::new(CountedStore {
                store,
                transactions: AtomicUsize::new(0),
                unavailable: AtomicBool::new(false),
            }),
            clock: socket.clone(),
            ids: Arc::new(CountingIds::default()),
        };
        let registered = application
            .apply_holder(
                machine.clone(),
                socket.target.router_run.clone(),
                HolderCommand::Register,
            )
            .await
            .unwrap();
        assert!(matches!(
            registered,
            HolderApplied::Answer {
                reply: HolderReply::Register(RegisterRunReply::Registered {}),
                ..
            }
        ));
        application.transactions.store.execute(
            "INSERT INTO approval_grant_leases(approval_grant_lease_id,organization_id,workspace_id,
             issuer_person_id,issuer_org_revision,issuer_person_revision,issuer_membership_generation,
             issuer_workspace_auth_epoch,target_kind,duration_preset,duration_ms,granted_at_ms,
             hard_expires_at_ms,state,created_at,updated_at) VALUES (
             '019ac19f-aa00-7000-8000-00000000b201','019ac19f-aa00-7000-8000-00000000a100',
             '019ac19f-aa00-7000-8000-00000000a1f0','019ac19f-aa00-7000-8000-00000000a1e0',
             3,4,1,1,'workspace_root','8h',28800000,0,28800000,'pending_activation',
             '1970-01-01T00:00:00.000Z','1970-01-01T00:00:00.000Z')"
        ).await;
        let delivery = ApprovalDelivery {
            application,
            transport: socket.clone(),
        };
        Self {
            delivery,
            socket,
            machine,
            waits: observed,
        }
    }

    async fn recover(&self) -> LinkCallCompletion {
        self.delivery
            .clone()
            .recover_round(
                self.machine.clone(),
                Some(self.socket.target.router_run.clone()),
                false,
            )
            .await;
        self.socket
            .task
            .lock()
            .unwrap()
            .take()
            .expect("expected a pending activation")
    }

    fn transactions(&self) -> usize {
        self.delivery
            .application
            .transactions
            .transactions
            .load(Ordering::SeqCst)
    }

    async fn next_wait(&mut self, task: &mut LinkCallCompletion) -> Option<Duration> {
        tokio::select! {
            () = task => None,
            duration = self.waits.recv() => Some(duration.unwrap()),
        }
    }
}

#[tokio::test]
async fn activation_budget_ends_after_three_sends_and_recovery_can_reoffer_the_row() {
    let mut fixture = ActivationFixture::open().await;
    let mut task = fixture.recover().await;
    let start = fixture.transactions();
    for delay in [5, 30] {
        assert_eq!(
            fixture.next_wait(&mut task).await,
            Some(Duration::from_secs(delay))
        );
        fixture.socket.advance(delay);
    }
    assert_eq!(fixture.next_wait(&mut task).await, None);
    fixture.socket.advance(7200);
    assert_eq!(fixture.transactions(), start + 2);
    assert_eq!(
        *fixture.socket.sent.lock().unwrap(),
        [(0, 28800000), (5000, 28795000), (35000, 28765000)]
    );
    assert_eq!(
        fixture
            .delivery
            .application
            .transactions
            .store
            .count(PENDING)
            .await,
        1
    );

    let mut later = fixture.recover().await;
    assert_eq!(
        fixture.next_wait(&mut later).await,
        Some(Duration::from_secs(5))
    );
    assert_eq!(fixture.socket.sent.lock().unwrap().len(), 4);
    fixture.socket.acknowledge();
    assert_eq!(fixture.next_wait(&mut later).await, None);
    assert_eq!(
        fixture.socket.sent.lock().unwrap().last(),
        Some(&(7235000, 21565000))
    );
}

#[tokio::test]
async fn acknowledgement_cancels_the_first_wait_without_a_recheck() {
    let mut fixture = ActivationFixture::open().await;
    let mut task = fixture.recover().await;
    let start = fixture.transactions();
    assert_eq!(
        fixture.next_wait(&mut task).await,
        Some(Duration::from_secs(5))
    );
    fixture.socket.acknowledge();
    assert_eq!(fixture.next_wait(&mut task).await, None);
    fixture.socket.advance(7200);
    assert_eq!(fixture.transactions(), start);
    assert_eq!(*fixture.socket.sent.lock().unwrap(), [(0, 28800000)]);
}

#[tokio::test]
async fn a_failed_deadline_read_ends_the_task_without_an_inner_retry() {
    let mut fixture = ActivationFixture::open().await;
    let mut task = fixture.recover().await;
    let start = fixture.transactions();
    assert_eq!(
        fixture.next_wait(&mut task).await,
        Some(Duration::from_secs(5))
    );
    fixture
        .delivery
        .application
        .transactions
        .unavailable
        .store(true, Ordering::SeqCst);
    fixture.socket.advance(5);
    assert_eq!(fixture.next_wait(&mut task).await, None);
    assert_eq!(fixture.transactions(), start + 1);
    assert_eq!(*fixture.socket.sent.lock().unwrap(), [(0, 28800000)]);
    assert_eq!(
        fixture
            .delivery
            .application
            .transactions
            .store
            .count(PENDING)
            .await,
        1
    );
}
