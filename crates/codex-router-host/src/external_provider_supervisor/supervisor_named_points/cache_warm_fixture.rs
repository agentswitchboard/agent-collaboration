//! Runs the supervisor and cache-warm runtime with mock Antigravity account doors.
#![expect(
    clippy::expect_used,
    clippy::indexing_slicing,
    reason = "The fixture must fail directly if a declared barrier or endpoint is missing."
)]
use super::super::ExternalProviderSupervisor;
pub use super::cache_warm_harness::{ChildStart, ProviderFrame};
use super::cache_warm_harness::{ConnectMockAcp, MockAccountStarter, MockProviderControls};
use crate::{
    composite_wake_delivery::WakeTierOutcome, external_provider_supervisor::ProfileLaunch,
    provider_session_setup::session_work_roots::ProviderWorkRoots,
    session_owner_door::SessionOwnerSnapshotObserver,
};
use codex_router_antigravity_pool::{AccountSlotTable, AntigravityAccountPool, PoolError};
use collaboration_protocol::{EndpointRef, OperationId, ProviderBindingIdentity, SessionRef};
use collaboration_runtime::provider_cache_warm::{
    SessionModelLedger, WarmModelFence, WarmPolicyResolver, WarmPromptFuture,
    WarmPromptRefusalReason, WarmPromptSubmitter, WarmRun,
};
use provider_session_machines::{
    session_lifecycle_machine::SessionLifecycle, session_owner::SessionSnapshot,
};
use router_clock::RuntimeClock;
use session_event_model::InputId;
use std::{
    path::PathBuf,
    sync::{Arc, Mutex as StdMutex, Weak, atomic::Ordering},
};
use switchboard_message_custody::wake_handover::{
    WakeDeliveryRequest, WakeHandoverOutcome, WakeHandoverUncertain,
};
use switchboard_message_system::keep_warm_tool_port::KeepWarmChangeNotice;
use switchboard_session_store::ProviderOperationStore;
use tokio::sync::{Mutex, mpsc, oneshot};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

#[derive(Clone, Debug)]
pub struct ObservedOwner {
    pub session: String,
    pub owner_seq: u64,
    pub snapshot: SessionSnapshot,
}

struct OwnerObserver(mpsc::UnboundedSender<ObservedOwner>);
impl SessionOwnerSnapshotObserver for OwnerObserver {
    fn observe(
        &self,
        session: &str,
        owner_seq: u64,
        _: &SessionSnapshot,
        current: &SessionSnapshot,
    ) {
        let _ended = self.0.send(ObservedOwner {
            session: session.to_owned(),
            owner_seq,
            snapshot: current.clone(),
        });
    }
}

pub(crate) trait WarmFixturePorts: Send + Sync {
    fn submitter(
        &self,
        supervisor: Arc<ExternalProviderSupervisor>,
        store: Arc<Mutex<ProviderOperationStore>>,
    ) -> Arc<dyn WarmPromptSubmitter>;
    fn install(
        &self,
        supervisor: &ExternalProviderSupervisor,
        endpoint: EndpointRef,
        clock: Arc<dyn RuntimeClock>,
        submitter: Arc<dyn WarmPromptSubmitter>,
        models: Arc<SessionModelLedger>,
        resolver: Arc<dyn WarmPolicyResolver>,
    );
    fn notify_policy_changed(&self, notice: &KeepWarmChangeNotice);
    fn shutdown(&self) -> std::pin::Pin<Box<dyn Future<Output = ()> + Send + '_>>;
}

struct ObservedSubmitter {
    submitter: Arc<dyn WarmPromptSubmitter>,
    started: mpsc::UnboundedSender<(SessionRef, InputId)>,
    completed: mpsc::UnboundedSender<(SessionRef, bool)>,
}
impl WarmPromptSubmitter for ObservedSubmitter {
    fn history(&self) -> Option<&dyn collaboration_runtime::provider_cache_warm::WarmHistory> {
        self.submitter.history()
    }
    fn submit_warm_prompt(
        &self,
        target: SessionRef,
        run: WarmRun,
        previous_pings: u32,
        input_id: InputId,
        fence: CancellationToken,
        model: WarmModelFence,
    ) -> WarmPromptFuture<'_> {
        Box::pin(async move {
            let _ended = self.started.send((target.clone(), input_id.clone()));
            let result = self
                .submitter
                .submit_warm_prompt(target.clone(), run, previous_pings, input_id, fence, model)
                .await;
            let _ended = self.completed.send((target, result.is_ok()));
            result
        })
    }
}

type WarmWakeAnswer = Option<Result<WakeHandoverOutcome, WakeHandoverUncertain>>;

pub struct CacheWarmFixture {
    pub supervisor: Arc<ExternalProviderSupervisor>,
    pub models: Arc<SessionModelLedger>,
    pub provider_frames: mpsc::UnboundedReceiver<ProviderFrame>,
    pub(super) warm_starts: mpsc::UnboundedReceiver<(SessionRef, InputId)>,
    pub warm_completions: mpsc::UnboundedReceiver<(SessionRef, bool)>,
    pub child_stopped: mpsc::UnboundedReceiver<Uuid>,
    endpoint: EndpointRef,
    pool: Arc<AntigravityAccountPool>,
    controls: Arc<MockProviderControls>,
    pub(crate) store: Arc<Mutex<ProviderOperationStore>>,
    warm: Arc<dyn WarmFixturePorts>,
    submitter: Arc<ObservedSubmitter>,
    approved_doors: Arc<StdMutex<Vec<Weak<dyn crate::HarnessConnection>>>>,
}

impl CacheWarmFixture {
    #[expect(
        clippy::too_many_arguments,
        reason = "Explicit inputs for test provider and warm composition"
    )]
    pub(super) async fn start(
        warm: Arc<dyn WarmFixturePorts>,
        identity: ProviderBindingIdentity,
        pool: Arc<AntigravityAccountPool>,
        boot_accounts: &[(Uuid, i64, bool)],
        store: Arc<Mutex<ProviderOperationStore>>,
        clock: Arc<dyn RuntimeClock>,
        resolver: Arc<dyn WarmPolicyResolver>,
        connect: ConnectMockAcp,
    ) -> Result<Self, PoolError> {
        let controls = Arc::new(MockProviderControls::default());
        let (provider_frames, frames) = mpsc::unbounded_channel();
        let (stopped, child_stopped) = mpsc::unbounded_channel();
        let starter = Arc::new(MockAccountStarter {
            controls: controls.clone(),
            clock: clock.clone(),
            provider_frames,
            child_stopped: stopped,
            connect,
        });
        let mut bindings = Vec::new();
        for &(id, revision, boot_live) in boot_accounts {
            if !boot_live {
                pool.retire_at_boot(id, revision)?;
                continue;
            }
            let (started, _) = starter.start_connection(id).await?;
            let mut binding = started(identity.clone());
            binding.profile = Some(ProfileLaunch {
                pool: pool.clone(),
                id,
                revision,
                starter: starter.clone(),
            });
            bindings.push(binding);
        }
        let endpoint = identity.endpoint;
        let supervisor = Arc::new(
            ExternalProviderSupervisor::new(bindings, store.clone(), clock.clone())
                .map_err(|_| PoolError::Unavailable)?,
        );
        supervisor.set_owner_human_id(
            message_board::HumanId::try_from("mock-owner".to_owned()).expect("fixture owner"),
        );
        let (started, warm_starts) = mpsc::unbounded_channel();
        let (completed, warm_completions) = mpsc::unbounded_channel();
        let submitter = Arc::new(ObservedSubmitter {
            submitter: warm.submitter(supervisor.clone(), store.clone()),
            started,
            completed,
        });
        let models = Arc::new(SessionModelLedger::default());
        warm.install(
            &supervisor,
            endpoint.clone(),
            clock,
            submitter.clone(),
            models.clone(),
            resolver,
        );
        Ok(Self {
            supervisor,
            models,
            provider_frames: frames,
            warm_starts,
            warm_completions,
            child_stopped,
            endpoint,
            pool,
            controls,
            store,
            warm,
            submitter,
            approved_doors: Arc::default(),
        })
    }

    pub fn table(
        &self,
    ) -> &AccountSlotTable<impl Send + Sync + 'static, impl Send + Sync + 'static> {
        self.supervisor
            .pool_for_test(&self.endpoint)
            .expect("account pool missing")
            .table()
            .expect("fixture slot table missing")
    }

    pub fn observe_owners(&self) -> mpsc::UnboundedReceiver<ObservedOwner> {
        self.supervisor
            .observe_cache_warm_test_owners(&self.endpoint)
    }

    pub fn owner_observer_count(&self, account: Uuid) -> Option<usize> {
        let door = self
            .supervisor
            .pool_for_test(&self.endpoint)
            .and_then(|pool| pool.table())?
            .get(account)?;
        Some(door.observers_installed.load(Ordering::Acquire))
    }

    pub fn on_exit(&self, account: Uuid) {
        self.supervisor
            .pool_for_test(&self.endpoint)
            .expect("account pool missing")
            .table()
            .expect("fixture table missing")
            .get(account)
            .expect("live fixture account missing")
            .retirement
            .cancel();
    }

    pub async fn hold_final_store_receipt(
        &self,
        target: &SessionRef,
        account: Uuid,
    ) -> impl FnOnce() + use<> {
        use super::super::{
            LiveOperation,
            provider_admission_policy::{AdmissionClass, AdmissionMode},
        };
        use crate::provider_operation_custody::CustodyEnd;
        let binding = &self.supervisor.controller.test_state().endpoints[&self.endpoint].identity;
        let live = Arc::new(LiveOperation::reserving(
            binding,
            Some(target.clone()),
            collaboration_protocol::ProviderOperationKind::ConversationPrompt,
            AdmissionMode::deferred(AdmissionClass::OwnerPlaced),
        ));
        live.admitted();
        let lease = self
            .pool
            .dispatch_lease(account)
            .await
            .expect("real shared profile lease");
        *live.lease.lock().expect("lease slot") = Some(Box::new(
            crate::external_provider_supervisor::account_doors::Lease { _lease: lease },
        ));
        let lane = live
            .begin_lane_write(&binding.generation, target, Arc::new(|| {}))
            .expect("missing store write");
        assert!(!live.finish_write(CustodyEnd::NoWrite));
        move || {
            lane.settle(CustodyEnd::Written);
            assert!(!live.holds_custody());
            assert!(
                live.lease.lock().expect("lease slot").is_none(),
                "settled record retained the auth lock"
            );
        }
    }

    pub fn pause_next_child_start(&self) -> oneshot::Receiver<ChildStart> {
        let (started, arrived) = oneshot::channel();
        assert!(
            self.controls
                .pause_start
                .lock()
                .expect("child pause")
                .replace(started)
                .is_none()
        );
        arrived
    }

    pub fn fail_next_child_start(&self, account: Uuid) {
        self.controls
            .fail_start
            .lock()
            .expect("failed starts")
            .insert(account);
    }

    pub fn spawn_count(&self) -> usize {
        self.controls.spawn_count.load(Ordering::SeqCst)
    }

    pub fn created_session_count(&self) -> usize {
        self.controls.created_sessions.load(Ordering::SeqCst)
    }

    pub fn release_turn(&self, target: &SessionRef) {
        self.controls
            .held_prompts
            .lock()
            .expect("held prompts")
            .remove(&String::from(target.session_id.clone()))
            .expect("held turn missing")
            .send(())
            .expect("live mock connection");
    }

    pub fn set_work_roots(&self, roots: Vec<PathBuf>) {
        self.supervisor
            .set_cache_warm_test_work_roots(&self.endpoint, roots);
    }

    pub fn work_roots(&self) -> Vec<PathBuf> {
        self.supervisor.work_roots_for(&self.endpoint).roots
    }

    pub fn attach_approval_probe(&self) {
        let approved = self.approved_doors.clone();
        self.supervisor.controller.test_state().endpoints[&self.endpoint].install_attachment(
            |hooks| {
                hooks.approval_hook = Some(Arc::new(move |door| {
                    approved
                        .lock()
                        .expect("approval hook probe")
                        .push(Arc::downgrade(&door.connection));
                }));
            },
        );
    }

    pub fn received_approval_hook(&self, account: Uuid) -> bool {
        let Some(door) = self
            .supervisor
            .pool_for_test(&self.endpoint)
            .expect("account pool missing")
            .table()
            .and_then(|table| table.get(account))
        else {
            return false;
        };
        let expected = Arc::downgrade(&door.connection);
        self.approved_doors
            .lock()
            .expect("approval hook probe")
            .iter()
            .any(|door| door.ptr_eq(&expected))
    }

    pub fn remember_requested_mode(&self, target: &SessionRef, mode: &str) {
        self.supervisor.controller.test_state().endpoints[&self.endpoint]
            .requested_modes
            .record_requested_mode(
                &String::from(target.session_id.clone()),
                crate::provider_session_setup::RequestedModeRecord {
                    requested_mode: Some(mode.into()),
                    mode_reason: None,
                },
            );
    }
    pub async fn inspected_mode(&self, target: &SessionRef) -> Option<String> {
        use collaboration_contracts::ProviderConversationBackend;
        self.supervisor
            .inspect_session(collaboration_protocol::ProviderSessionInspectRequest {
                target: target.clone(),
            })
            .await
            .expect("inspect pinned session")
            .requested_mode
    }

    pub fn requested_mode(&self, target: &SessionRef) -> Option<String> {
        self.supervisor.controller.test_state().endpoints[&self.endpoint]
            .requested_modes
            .requested_mode(&String::from(target.session_id.clone()))
            .requested_mode
    }

    pub fn schedule_is_active(&self, target: &SessionRef) -> bool {
        self.supervisor
            .schedule_targets(target.session_id.clone())
            .any(|candidate| &candidate == target)
    }

    pub fn policy_changed(&self, notice: &KeepWarmChangeNotice) {
        self.warm.notify_policy_changed(notice);
    }

    pub fn live_run(observation: &ObservedOwner) -> Option<WarmRun> {
        let SessionLifecycle::Live { generation } = observation.snapshot.lifecycle else {
            return None;
        };
        Some(WarmRun {
            owner_seq: observation.owner_seq,
            owner: observation.snapshot.owner,
            generation,
        })
    }

    pub async fn fence_dispatch(&self, target: &SessionRef) -> bool {
        self.supervisor
            .fence_dispatch(target, &OperationId::generate())
            .await
            .is_ok()
    }

    pub async fn try_warm(
        &self,
        target: &SessionRef,
        run: WarmRun,
    ) -> Result<(), WarmPromptRefusalReason> {
        self.submitter
            .submitter
            .submit_warm_prompt(
                target.clone(),
                run,
                0,
                InputId::generate(),
                CancellationToken::new(),
                WarmModelFence::AnyModel,
            )
            .await
    }

    pub async fn wake(&self, request: &WakeDeliveryRequest) -> WarmWakeAnswer {
        match self
            .supervisor
            .wake_delivery_tier(
                request.target.machine_id.clone(),
                "Cache Warm Test Mac"
                    .to_owned()
                    .try_into()
                    .expect("machine label"),
            )
            .offer_wake(request)
            .await
        {
            WakeTierOutcome::NotMine => None,
            WakeTierOutcome::Handled(result) => Some(result),
        }
    }

    pub async fn shutdown(&self) {
        self.warm.shutdown().await;
        self.supervisor
            .shutdown()
            .await
            .expect("fixture supervisor shutdown");
    }
}

impl ExternalProviderSupervisor {
    pub fn set_cache_warm_test_work_roots(&self, endpoint: &EndpointRef, roots: Vec<PathBuf>) {
        self.set_work_roots(endpoint, ProviderWorkRoots { roots });
    }

    pub fn observe_cache_warm_test_owners(
        &self,
        endpoint: &EndpointRef,
    ) -> mpsc::UnboundedReceiver<ObservedOwner> {
        let (sender, receiver) = mpsc::unbounded_channel();
        assert!(self.install_owner_snapshot_observer(endpoint, Arc::new(OwnerObserver(sender))));
        receiver
    }
}
