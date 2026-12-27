//! Route the id-only prompt. Only a real control route can report receipt.
//!
//! Awake tiers run first (managed live run, Codex, Claude terminal). Only when every awake
//! tier answers `NotHere` does the managed adapter check whether the Router owns an open
//! saved session and wake it (`T-0257`).
use crate::{
    ExternalProviderSupervisor, LiveSessionOwnershipCheck,
    approval_notice_book::NoticeBook,
    codex_app_server_notice_delivery::CodexAppServerNoticeAdapter,
    external_provider_supervisor::{
        ApprovalNoticeWakePort, ManagedApprovalNoticePort, NoticeCredentials, WakeSavedStateCheck,
        WakeSessionLoad, single_notice_prompt,
    },
    host_push_delivery::HostPushDelivery,
    provider_acp_session_loading::{
        ProviderSessionLoadOutcome, ProviderSessionLoadRejection, ensure_provider_session_loaded,
        saved_session_desired_state,
    },
};
use collaboration_contracts::LoadPolicy;
use collaboration_protocol::SessionRef as ProviderSessionRef;
use futures_util::future::BoxFuture;
use router_clock::{RuntimeClock, timeout};
use std::{
    sync::{Arc, Weak},
    time::Duration,
};
use switchboard_message_custody::fallback_nudge::{
    FallbackNudgePort, WaitingFallbackBatch, WaitingFallbackPayload,
};
use switchboard_message_system::approval_notice_driver::{
    ApprovalNoticeDelivery as Answer, ApprovalNoticeDeliveryPort, ApprovalRequestId,
    CentralSessionId,
};
use switchboard_session_store::ProviderOperationStore;
use switchboard_session_store_contracts::SavedSessionCommand;
use tokio::sync::Mutex;
use workspace_ids::{MachineId, SessionRef};

const APPROVAL_TIER_WRITE_BUDGET: Duration = Duration::from_secs(5);
type Lookup = Arc<
    dyn Fn(CentralSessionId) -> BoxFuture<'static, Result<Option<SessionRef>, ()>> + Send + Sync,
>;
pub type ApprovalNoticeTier =
    Arc<dyn Fn(&MachineId, SessionRef, String) -> BoxFuture<'static, Answer> + Send + Sync>;
pub(crate) type Tier = ApprovalNoticeTier;

#[derive(Clone)]
pub(crate) struct CompositeApprovalNoticeDeliveryPort {
    book: NoticeBook,
    machine: Option<MachineId>,
    lookup: Lookup,
    managed: Option<Arc<dyn ManagedApprovalNoticePort>>,
    codex: Tier,
    claude: Tier,
    fallback: Option<Arc<dyn FallbackNudgePort>>,
    clock: Arc<dyn RuntimeClock>,
}

fn credentials_lookup(credentials: NoticeCredentials) -> Lookup {
    Arc::new(move |session| {
        let slot = credentials.clone();
        Box::pin(async move {
            let store = slot.get().ok_or(())?;
            let row = store
                .lock()
                .await
                .lookup_session_credential_by_central_id(&session)
                .await
                .map_err(|_| ())?;
            Ok(row.map(|r| SessionRef {
                machine_id: r.machine_id,
                session_id: r.agent_session_id,
            }))
        })
    })
}

struct CompositeWakeBridge {
    supervisor: Arc<ExternalProviderSupervisor>,
    store: Weak<Mutex<ProviderOperationStore>>,
    ownership: Arc<dyn LiveSessionOwnershipCheck>,
    book: NoticeBook,
    machine: Option<MachineId>,
    lookup: Lookup,
    codex: Tier,
    claude: Tier,
    fallback: Option<Arc<dyn FallbackNudgePort>>,
    clock: Arc<dyn RuntimeClock>,
}

impl ApprovalNoticeWakePort for CompositeWakeBridge {
    fn check_saved_state(
        &self,
        target: &ProviderSessionRef,
    ) -> BoxFuture<'static, WakeSavedStateCheck> {
        let supervisor = self.supervisor.clone();
        let store = self.store.clone();
        let target = target.clone();
        Box::pin(async move {
            let Some(store) = store.upgrade() else {
                return WakeSavedStateCheck::Unreadable;
            };
            match store.lock().await.session_record(&target).await {
                Ok(Some(_)) => {}
                Ok(None) => return WakeSavedStateCheck::MissingRecord,
                Err(_) => return WakeSavedStateCheck::Unreadable,
            }
            let session_id = String::from(target.session_id.clone());
            match saved_session_desired_state(&supervisor, &store, &session_id).await {
                Ok(Some(state)) => match state.authorize(SavedSessionCommand::Wake) {
                    Ok(()) => WakeSavedStateCheck::Open,
                    Err(_) => WakeSavedStateCheck::ClosedOrArchived,
                },
                Ok(None) => WakeSavedStateCheck::MissingRecord,
                Err(_) => WakeSavedStateCheck::Unreadable,
            }
        })
    }

    fn load_session(&self, target: &ProviderSessionRef) -> BoxFuture<'static, WakeSessionLoad> {
        let supervisor = self.supervisor.clone();
        let store = self.store.clone();
        let ownership = self.ownership.clone();
        let target = target.clone();
        Box::pin(async move {
            let Some(store) = store.upgrade() else {
                return WakeSessionLoad::FailedForNow;
            };
            match ensure_provider_session_loaded(
                &supervisor,
                &store,
                ownership.as_ref(),
                &target,
                LoadPolicy::MayLoad,
            )
            .await
            {
                ProviderSessionLoadOutcome::Ready | ProviderSessionLoadOutcome::AlreadyLoaded => {
                    WakeSessionLoad::Loaded
                }
                ProviderSessionLoadOutcome::LiveElsewhere => WakeSessionLoad::LiveElsewhere,
                ProviderSessionLoadOutcome::MissingRecord => {
                    WakeSessionLoad::GoneForGood("missing_record")
                }
                ProviderSessionLoadOutcome::UnsupportedLoad => {
                    WakeSessionLoad::GoneForGood("unsupported_load")
                }
                ProviderSessionLoadOutcome::Rejected {
                    reason: ProviderSessionLoadRejection::SessionNotFound { .. },
                    ..
                } => WakeSessionLoad::GoneForGood("session_not_found"),
                ProviderSessionLoadOutcome::ClosedWhileLoading { .. } => {
                    WakeSessionLoad::GoneForGood("closed_while_loading")
                }
                ProviderSessionLoadOutcome::NotLoaded
                | ProviderSessionLoadOutcome::Unavailable { .. }
                | ProviderSessionLoadOutcome::Rejected {
                    reason: ProviderSessionLoadRejection::ProviderRejected { .. },
                    ..
                } => WakeSessionLoad::FailedForNow,
            }
        })
    }

    fn offer_awake_tiers(
        &self,
        session: CentralSessionId,
        request_id: ApprovalRequestId,
    ) -> BoxFuture<'static, Answer> {
        let book = self.book.clone();
        let machine = self.machine.clone();
        let lookup = self.lookup.clone();
        let codex = self.codex.clone();
        let claude = self.claude.clone();
        let clock = self.clock.clone();
        Box::pin(async move {
            let Ok(Some(target)) = lookup(session.clone()).await else {
                return Answer::NotHere;
            };
            let Some(machine) = machine.as_ref() else {
                return Answer::NotHere;
            };
            if &target.machine_id != machine {
                return Answer::NotHere;
            }
            let mut submission = match book.claim(&session, &request_id, clock.as_ref()).await {
                Ok(submission) => submission,
                Err(answer) => return answer,
            };
            for tier in [codex, claude] {
                submission.submitting();
                let write = tier(machine, target.clone(), single_notice_prompt(&request_id));
                let answer = timeout(clock.as_ref(), APPROVAL_TIER_WRITE_BUDGET, write)
                    .await
                    .unwrap_or(Answer::NotKnown);
                if answer != Answer::NotHere {
                    return submission.finish(answer);
                }
            }
            submission.prevented();
            submission.finish(Answer::NotHere)
        })
    }

    fn enqueue_fallback(
        &self,
        session: CentralSessionId,
        request_ids: Vec<ApprovalRequestId>,
    ) -> BoxFuture<'static, ()> {
        let fallback = self.fallback.clone();
        let machine = self.machine.clone();
        let lookup = self.lookup.clone();
        Box::pin(async move {
            if request_ids.is_empty() {
                return;
            }
            let (Some(port), Some(machine)) = (fallback, machine) else {
                return;
            };
            let Ok(Some(target)) = lookup(session).await else {
                return;
            };
            if target.machine_id != machine {
                return;
            }
            port.enqueue_waiting(WaitingFallbackBatch {
                target,
                payload: WaitingFallbackPayload::ApprovalNotice {
                    approval_ids: request_ids,
                },
            });
        })
    }
}

impl CompositeApprovalNoticeDeliveryPort {
    pub(crate) fn new(
        machine: Option<MachineId>,
        credentials: NoticeCredentials,
        push: Arc<HostPushDelivery>,
    ) -> Self {
        let book = NoticeBook::default();
        let lookup = credentials_lookup(credentials.clone());
        let native = push.clone();
        let peer = push.clone();
        let codex: Tier = Arc::new(move |machine, target, prompt| {
            let adapter = CodexAppServerNoticeAdapter::new(
                native.codex_route(),
                native.routes.codex_endpoint.clone(),
                machine.clone(),
                native.clock.clone(),
            );
            Box::pin(async move { adapter.approval(&target, prompt).await })
        });
        let claude: Tier = Arc::new(move |machine, target, prompt| {
            let terminals = peer.claude_terminals(machine);
            let enabled = peer.fallback.is_some();
            Box::pin(async move { terminals.approval(&target, &prompt, enabled).await })
        });
        let fallback = push.fallback.clone();
        let clock = push.clock.clone();
        let managed = push.provider_supervisor.as_ref().map(|supervisor| {
            let wake = push
                .provider_store
                .as_ref()
                .zip(push.ownership.as_ref())
                .map(|(store, ownership)| {
                    Arc::new(CompositeWakeBridge {
                        supervisor: supervisor.clone(),
                        store: store.clone(),
                        ownership: ownership.clone(),
                        book: book.clone(),
                        machine: machine.clone(),
                        lookup: lookup.clone(),
                        codex: codex.clone(),
                        claude: claude.clone(),
                        fallback: fallback.clone(),
                        clock: clock.clone(),
                    }) as Arc<dyn ApprovalNoticeWakePort>
                });
            supervisor.approval_notice_delivery_port(credentials.clone(), book.clone(), wake)
        });
        Self {
            book,
            machine,
            lookup,
            managed,
            codex,
            claude,
            fallback,
            clock,
        }
    }
}

/// Inputs for composing the real composite approval-notice port in integration tests.
#[cfg(any(test, feature = "test-support"))]
pub struct CompositeApprovalNoticeTestConfig {
    pub machine: MachineId,
    pub credentials: NoticeCredentials,
    pub supervisor: Arc<ExternalProviderSupervisor>,
    pub store: Weak<Mutex<ProviderOperationStore>>,
    pub ownership: Arc<dyn LiveSessionOwnershipCheck>,
    pub pauses: Option<Arc<dyn crate::NoticeDeliveryPauses>>,
    pub codex: Option<ApprovalNoticeTier>,
    pub claude: Option<ApprovalNoticeTier>,
    pub fallback: Option<Arc<dyn FallbackNudgePort>>,
}

/// Builds the real `CompositeApprovalNoticeDeliveryPort` (awake tiers first, then managed wake
/// over the shared loader and `Weak` provider store) for integration tests.
#[cfg(any(test, feature = "test-support"))]
pub fn composite_approval_notice_delivery_port_for_test(
    config: CompositeApprovalNoticeTestConfig,
) -> Arc<dyn ApprovalNoticeDeliveryPort> {
    let book = NoticeBook::default();
    let lookup = credentials_lookup(config.credentials.clone());
    let not_here: Tier = Arc::new(|_, _, _| Box::pin(std::future::ready(Answer::NotHere)));
    let codex = config.codex.unwrap_or_else(|| not_here.clone());
    let claude = config.claude.unwrap_or(not_here);
    let clock = config.supervisor.clock();
    let machine = Some(config.machine);
    let wake: Arc<dyn ApprovalNoticeWakePort> = Arc::new(CompositeWakeBridge {
        supervisor: config.supervisor.clone(),
        store: config.store,
        ownership: config.ownership,
        book: book.clone(),
        machine: machine.clone(),
        lookup: lookup.clone(),
        codex: codex.clone(),
        claude: claude.clone(),
        fallback: config.fallback.clone(),
        clock: clock.clone(),
    });
    let managed = config
        .supervisor
        .approval_notice_delivery_port_with_wake_and_pauses(
            config.credentials,
            book.clone(),
            Some(wake),
            config.pauses,
        );
    Arc::new(CompositeApprovalNoticeDeliveryPort {
        book,
        machine,
        lookup,
        managed: Some(managed),
        codex,
        claude,
        fallback: config.fallback,
        clock,
    })
}

impl ApprovalNoticeDeliveryPort for CompositeApprovalNoticeDeliveryPort {
    fn deliver_notice(
        &self,
        session: CentralSessionId,
        request_id: ApprovalRequestId,
    ) -> BoxFuture<'static, Answer> {
        let routes = self.clone();
        Box::pin(async move {
            let target = match (routes.lookup)(session.clone()).await {
                Ok(Some(target)) => target,
                Ok(None) => return Answer::NotHere,
                Err(()) => return Answer::Failed,
            };
            let Some(machine) = routes.machine.as_ref() else {
                return Answer::NotHere;
            };
            if &target.machine_id != machine {
                return Answer::NotHere;
            }
            if let Some(managed) = &routes.managed {
                let result = managed
                    .deliver_notice(session.clone(), request_id.clone())
                    .await;
                if result != Answer::NotHere {
                    return result;
                }
            }
            let mut submission = match routes
                .book
                .claim(&session, &request_id, routes.clock.as_ref())
                .await
            {
                Ok(submission) => submission,
                Err(answer) => return answer,
            };
            for tier in [routes.codex, routes.claude] {
                submission.submitting();
                let write = tier(machine, target.clone(), single_notice_prompt(&request_id));
                let answer = timeout(routes.clock.as_ref(), APPROVAL_TIER_WRITE_BUDGET, write)
                    .await
                    .unwrap_or(Answer::NotKnown);
                if answer != Answer::NotHere {
                    return submission.finish(answer);
                }
            }
            submission.prevented();
            if let Some(managed) = &routes.managed {
                let woken = managed
                    .wake_if_managed(session.clone(), request_id.clone())
                    .await;
                if woken != Answer::NotHere {
                    return submission.finish(woken);
                }
            }
            if let Some(port) = routes.fallback {
                port.enqueue_waiting(WaitingFallbackBatch {
                    target,
                    payload: WaitingFallbackPayload::ApprovalNotice {
                        approval_ids: vec![request_id],
                    },
                });
            }
            submission.finish(Answer::NotHere)
        })
    }
}

#[cfg(test)]
#[path = "composite_approval_notice_delivery_test.rs"]
mod tests;
