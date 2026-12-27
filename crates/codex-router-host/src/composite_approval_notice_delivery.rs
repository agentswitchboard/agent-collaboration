//! Route the id-only prompt. Only a real control route can report receipt.
//!
//! Awake tiers run first in one shared order: managed live run, Claude terminal, then Codex
//! (skipped when the saved credential record names another program). Only when every awake
//! tier answers `NotHere` does the managed adapter check whether the Router owns an open
//! saved session and wake it (`T-0257`). An open unwritable terminal with Rex enabled sends
//! the Rex fallback nudge at once and never wakes a managed run.
use crate::{
    ExternalProviderSupervisor, LiveSessionOwnershipCheck,
    approval_notice_book::{NoticeBook, Submission},
    claude_peer_notice_delivery::TerminalApprovalOutcome,
    codex_app_server_notice_delivery::CodexAppServerNoticeAdapter,
    external_provider_supervisor::{
        ApprovalNoticeWakePort, AwakeTierOfferOutcome, ManagedApprovalNoticePort,
        NoticeCredentials, WakeSavedStateCheck, WakeSessionLoad, single_notice_prompt,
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
use switchboard_credentials_store::StoredCredentialHarness;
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

#[derive(Clone, Debug, Eq, PartialEq)]
struct ResolvedNoticeTarget {
    target: SessionRef,
    /// Saved program from `credentials.sqlite` (`None` only in synthetic unit tests).
    program: Option<StoredCredentialHarness>,
}

type Lookup = Arc<
    dyn Fn(CentralSessionId) -> BoxFuture<'static, Result<Option<ResolvedNoticeTarget>, ()>>
        + Send
        + Sync,
>;
pub type ApprovalNoticeTier =
    Arc<dyn Fn(&MachineId, SessionRef, String) -> BoxFuture<'static, Answer> + Send + Sync>;
pub(crate) type Tier = ApprovalNoticeTier;
type TerminalTier = Arc<
    dyn Fn(&MachineId, SessionRef, String) -> BoxFuture<'static, TerminalApprovalOutcome>
        + Send
        + Sync,
>;

#[derive(Clone)]
pub(crate) struct CompositeApprovalNoticeDeliveryPort {
    book: NoticeBook,
    machine: Option<MachineId>,
    lookup: Lookup,
    managed: Option<Arc<dyn ManagedApprovalNoticePort>>,
    claude: TerminalTier,
    codex: Tier,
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
            Ok(row.map(|r| ResolvedNoticeTarget {
                target: SessionRef {
                    machine_id: r.machine_id,
                    session_id: r.agent_session_id,
                },
                program: Some(r.agent_program),
            }))
        })
    })
}

fn wrap_answer_tier_as_terminal(tier: Tier) -> TerminalTier {
    Arc::new(move |machine, target, prompt| {
        let future = tier(machine, target, prompt);
        Box::pin(async move {
            match future.await {
                Answer::NotHere => TerminalApprovalOutcome::NotHere,
                answer @ (Answer::Received | Answer::Kept | Answer::NotKnown | Answer::Failed) => {
                    TerminalApprovalOutcome::Answered(answer)
                }
            }
        })
    })
}

/// Shared awake-tier step used by both `deliver_notice` and `offer_awake_tiers` so their
/// order and program filter can never diverge: Claude terminal first, then Codex (only when
/// the saved record does not name another program).
async fn try_awake_tiers(
    machine: &MachineId,
    resolved: &ResolvedNoticeTarget,
    prompt: &str,
    claude: &TerminalTier,
    codex: &Tier,
    submission: &mut Submission,
    clock: &dyn RuntimeClock,
) -> TerminalApprovalOutcome {
    submission.submitting();
    let claude_write = claude(machine, resolved.target.clone(), prompt.to_owned());
    let claude_outcome = timeout(clock, APPROVAL_TIER_WRITE_BUDGET, claude_write)
        .await
        .unwrap_or(TerminalApprovalOutcome::Answered(Answer::NotKnown));
    match claude_outcome {
        TerminalApprovalOutcome::NotHere => {}
        outcome @ (TerminalApprovalOutcome::FallbackNudge
        | TerminalApprovalOutcome::Answered(_)) => return outcome,
    }

    let can_be_codex = matches!(
        resolved.program,
        None | Some(StoredCredentialHarness::Codex)
    );
    if !can_be_codex {
        return TerminalApprovalOutcome::NotHere;
    }

    submission.submitting();
    let codex_write = codex(machine, resolved.target.clone(), prompt.to_owned());
    let codex_answer = timeout(clock, APPROVAL_TIER_WRITE_BUDGET, codex_write)
        .await
        .unwrap_or(Answer::NotKnown);
    if codex_answer != Answer::NotHere {
        return TerminalApprovalOutcome::Answered(codex_answer);
    }
    TerminalApprovalOutcome::NotHere
}

struct CompositeWakeBridge {
    supervisor: Arc<ExternalProviderSupervisor>,
    store: Weak<Mutex<ProviderOperationStore>>,
    ownership: Arc<dyn LiveSessionOwnershipCheck>,
    book: NoticeBook,
    machine: Option<MachineId>,
    lookup: Lookup,
    claude: TerminalTier,
    codex: Tier,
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
    ) -> BoxFuture<'static, AwakeTierOfferOutcome> {
        let book = self.book.clone();
        let machine = self.machine.clone();
        let lookup = self.lookup.clone();
        let claude = self.claude.clone();
        let codex = self.codex.clone();
        let clock = self.clock.clone();
        Box::pin(async move {
            let Ok(Some(resolved)) = lookup(session.clone()).await else {
                return AwakeTierOfferOutcome::NotSettled;
            };
            let Some(machine) = machine.as_ref() else {
                return AwakeTierOfferOutcome::NotSettled;
            };
            if &resolved.target.machine_id != machine {
                return AwakeTierOfferOutcome::NotSettled;
            }
            let mut submission = match book.claim(&session, &request_id, clock.as_ref()).await {
                Ok(submission) => submission,
                Err(Answer::Received | Answer::NotKnown) => {
                    return AwakeTierOfferOutcome::Settled;
                }
                Err(Answer::NotHere | Answer::Kept | Answer::Failed) => {
                    return AwakeTierOfferOutcome::NotSettled;
                }
            };
            let prompt = single_notice_prompt(&request_id);
            match try_awake_tiers(
                machine,
                &resolved,
                &prompt,
                &claude,
                &codex,
                &mut submission,
                clock.as_ref(),
            )
            .await
            {
                TerminalApprovalOutcome::Answered(answer) => {
                    let settled = submission.finish(answer);
                    if matches!(settled, Answer::Received | Answer::NotKnown) {
                        AwakeTierOfferOutcome::Settled
                    } else {
                        AwakeTierOfferOutcome::NotSettled
                    }
                }
                TerminalApprovalOutcome::FallbackNudge => {
                    submission.prevented();
                    let _ = submission.finish(Answer::NotHere);
                    AwakeTierOfferOutcome::FallbackNudge
                }
                TerminalApprovalOutcome::NotHere => {
                    submission.prevented();
                    let _ = submission.finish(Answer::NotHere);
                    AwakeTierOfferOutcome::NotSettled
                }
            }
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
            let Ok(Some(resolved)) = lookup(session).await else {
                return;
            };
            if resolved.target.machine_id != machine {
                return;
            }
            port.enqueue_waiting(WaitingFallbackBatch {
                target: resolved.target,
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
        let claude: TerminalTier = Arc::new(move |machine, target, prompt| {
            let terminals = peer.claude_terminals(machine);
            let enabled = peer.fallback.is_some();
            Box::pin(async move { terminals.approval_outcome(&target, &prompt, enabled).await })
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
                        claude: claude.clone(),
                        codex: codex.clone(),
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
            claude,
            codex,
            fallback,
            clock,
        }
    }
}

/// Wraps a real `CodexAppServerDeliveryRoute` behind the real `CodexAppServerNoticeAdapter`
/// for integration tests.
#[cfg(any(test, feature = "test-support"))]
pub fn codex_approval_notice_tier_for_test(
    route: Arc<collaboration_runtime::CodexAppServerDeliveryRoute>,
    codex_endpoint: collaboration_protocol::EndpointRef,
    clock: Arc<dyn RuntimeClock>,
) -> ApprovalNoticeTier {
    Arc::new(move |machine, target, prompt| {
        let adapter = CodexAppServerNoticeAdapter::new(
            route.clone(),
            codex_endpoint.clone(),
            machine.clone(),
            clock.clone(),
        );
        Box::pin(async move { adapter.approval(&target, prompt).await })
    })
}

#[cfg(any(test, feature = "test-support"))]
fn default_real_codex_tier_for_test(clock: Arc<dyn RuntimeClock>) -> Tier {
    let Ok(service_id) = collaboration_protocol::UuidIdentity::try_from(
        "00000000-0000-4000-8000-000000000001".to_owned(),
    ) else {
        return Arc::new(|_, _, _| Box::pin(std::future::ready(Answer::Failed)));
    };
    let Ok(endpoint_id) = collaboration_protocol::EndpointId::try_from("codex-local".to_owned())
    else {
        return Arc::new(|_, _, _| Box::pin(std::future::ready(Answer::Failed)));
    };
    let endpoint = collaboration_protocol::EndpointRef {
        service_id: service_id.clone(),
        endpoint_id,
    };
    let directory = collaboration_runtime::EndpointDirectory::new(service_id.clone());
    let route = Arc::new(collaboration_runtime::CodexAppServerDeliveryRoute::new(
        service_id,
        directory,
        collaboration_runtime::NativeControlBackend {
            endpoint: endpoint.clone(),
            gate: collaboration_runtime::NativeGenerationGate::default(),
            codex_home: std::path::PathBuf::new(),
        },
        Arc::new(collaboration_runtime::UnmaterializedThreadHolder::new()),
    ));
    codex_approval_notice_tier_for_test(route, endpoint, clock)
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
    /// Defaults to the real `CodexAppServerNoticeAdapter` over an unactivated
    /// `CodexAppServerDeliveryRoute` (no Codex app-server running).
    pub codex: Option<ApprovalNoticeTier>,
    pub claude: Option<ApprovalNoticeTier>,
    pub fallback: Option<Arc<dyn FallbackNudgePort>>,
}

/// Builds the real `CompositeApprovalNoticeDeliveryPort` (awake tiers first: managed live run,
/// Claude terminal, then Codex for Codex sessions; then managed wake over the shared loader
/// and `Weak` provider store) for integration tests.
#[cfg(any(test, feature = "test-support"))]
pub fn composite_approval_notice_delivery_port_for_test(
    config: CompositeApprovalNoticeTestConfig,
) -> Arc<dyn ApprovalNoticeDeliveryPort> {
    let book = NoticeBook::default();
    let lookup = credentials_lookup(config.credentials.clone());
    let clock = config.supervisor.clock();
    let not_here: Tier = Arc::new(|_, _, _| Box::pin(std::future::ready(Answer::NotHere)));
    let codex = config
        .codex
        .unwrap_or_else(|| default_real_codex_tier_for_test(clock.clone()));
    let claude = wrap_answer_tier_as_terminal(config.claude.unwrap_or(not_here));
    let machine = Some(config.machine);
    let wake: Arc<dyn ApprovalNoticeWakePort> = Arc::new(CompositeWakeBridge {
        supervisor: config.supervisor.clone(),
        store: config.store,
        ownership: config.ownership,
        book: book.clone(),
        machine: machine.clone(),
        lookup: lookup.clone(),
        claude: claude.clone(),
        codex: codex.clone(),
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
        claude,
        codex,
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
            let resolved = match (routes.lookup)(session.clone()).await {
                Ok(Some(resolved)) => resolved,
                Ok(None) => return Answer::NotHere,
                Err(()) => return Answer::Failed,
            };
            let Some(machine) = routes.machine.as_ref() else {
                return Answer::NotHere;
            };
            if &resolved.target.machine_id != machine {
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
            let prompt = single_notice_prompt(&request_id);
            let awake = try_awake_tiers(
                machine,
                &resolved,
                &prompt,
                &routes.claude,
                &routes.codex,
                &mut submission,
                routes.clock.as_ref(),
            )
            .await;
            let skip_wake = match awake {
                TerminalApprovalOutcome::Answered(answer) => return submission.finish(answer),
                TerminalApprovalOutcome::FallbackNudge => true,
                TerminalApprovalOutcome::NotHere => false,
            };
            submission.prevented();
            if !skip_wake && let Some(managed) = &routes.managed {
                let woken = managed
                    .wake_if_managed(session.clone(), request_id.clone())
                    .await;
                if woken != Answer::NotHere {
                    return submission.finish(woken);
                }
            }
            if let Some(port) = routes.fallback {
                port.enqueue_waiting(WaitingFallbackBatch {
                    target: resolved.target,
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
