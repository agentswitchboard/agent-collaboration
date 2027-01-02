//! Wake bridge connecting `ApprovalNoticeWakePort` to the shared provider loader, real
//! Claude terminal pre-load check, awake-tier redelivery, and Rex fallback nudges (`T-0257`).

use std::sync::{Arc, Weak};

use collaboration_contracts::LoadPolicy;
use collaboration_protocol::SessionRef as ProviderSessionRef;
use futures_util::future::BoxFuture;
use router_clock::RuntimeClock;
use switchboard_credentials_store::StoredCredentialHarness;
use switchboard_message_custody::fallback_nudge::{
    FallbackNudgePort, WaitingFallbackBatch, WaitingFallbackPayload,
};
use switchboard_message_system::approval_notice_driver::{
    ApprovalNoticeDelivery as Answer, ApprovalRequestId, CentralSessionId,
};
use switchboard_session_store::ProviderOperationStore;
use switchboard_session_store_contracts::SavedSessionCommand;
use tokio::sync::Mutex;
use workspace_ids::MachineId;

use super::{CodexTier, Lookup, TerminalApprovalTier, TerminalCheck, try_awake_tiers};
use crate::{
    ExternalProviderSupervisor, LiveSessionOwnershipCheck,
    approval_notice_book::NoticeBook,
    claude_peer_notice_delivery::TerminalApprovalOutcome,
    external_provider_supervisor::{
        ApprovalNoticeWakePort, AwakeTierOfferOutcome, TerminalPreLoadCheck, WakeSavedStateCheck,
        WakeSessionLoad, single_notice_prompt,
    },
    provider_acp_session_loading::{
        ProviderSessionLoadOutcome, ProviderSessionLoadRejection, ensure_provider_session_loaded,
    },
};

pub(super) struct CompositeWakeBridge {
    pub(super) supervisor: Arc<ExternalProviderSupervisor>,
    pub(super) store: Weak<Mutex<ProviderOperationStore>>,
    pub(super) ownership: Arc<dyn LiveSessionOwnershipCheck>,
    pub(super) book: NoticeBook,
    pub(super) machine: Option<MachineId>,
    pub(super) lookup: Lookup,
    pub(super) claude: Arc<dyn TerminalApprovalTier>,
    pub(super) claude_check: TerminalCheck,
    pub(super) codex: CodexTier,
    pub(super) fallback: Option<Arc<dyn FallbackNudgePort>>,
    pub(super) clock: Arc<dyn RuntimeClock>,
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
            if switchboard_session_store::ProviderOperationStore::wait_for_account(&store, &target)
                .await
                .is_err()
            {
                return WakeSavedStateCheck::Unreadable;
            }
            let slot = supervisor.registration_slot();
            let registrar = slot.get();
            let saved = if let Some(registrar) = registrar {
                use switchboard_session_registration::SessionCloseReopenError;
                match registrar.session_state_with_closures(&target).await {
                    Ok(state) => state,
                    Err(SessionCloseReopenError::SessionEnded) => {
                        return WakeSavedStateCheck::ClosedOrArchived;
                    }
                    Err(SessionCloseReopenError::NoSuchSession) => {
                        return WakeSavedStateCheck::MissingRecord;
                    }
                    Err(_) => return WakeSavedStateCheck::Unreadable,
                }
            } else {
                let Ok(state) = store.lock().await.session_state_for_target(&target).await else {
                    return WakeSavedStateCheck::Unreadable;
                };
                state
            };
            let Some((state, _)) = saved else {
                return WakeSavedStateCheck::MissingRecord;
            };
            if state.authorize(SavedSessionCommand::Wake).is_err() {
                return WakeSavedStateCheck::ClosedOrArchived;
            }
            // The registrar can also find an interactive credential without a managed record.
            if registrar.is_some() {
                match store.lock().await.session_record(&target).await {
                    Ok(Some(_)) => {}
                    Ok(None) => return WakeSavedStateCheck::MissingRecord,
                    Err(_) => return WakeSavedStateCheck::Unreadable,
                }
            }
            WakeSavedStateCheck::Open
        })
    }

    fn check_terminal_before_load(
        &self,
        session: CentralSessionId,
    ) -> BoxFuture<'static, TerminalPreLoadCheck> {
        let lookup = self.lookup.clone();
        let machine = self.machine.clone();
        let claude_check = self.claude_check.clone();
        Box::pin(async move {
            let Ok(Some(resolved)) = lookup(session).await else {
                return TerminalPreLoadCheck::Absent;
            };
            let Some(machine) = machine.as_ref() else {
                return TerminalPreLoadCheck::Absent;
            };
            if &resolved.target.machine_id != machine {
                return TerminalPreLoadCheck::Absent;
            }
            match resolved.program {
                Some(StoredCredentialHarness::Claude) | None => {
                    claude_check(machine, resolved.target).await
                }
                Some(
                    StoredCredentialHarness::Codex
                    | StoredCredentialHarness::Cursor
                    | StoredCredentialHarness::Antigravity,
                ) => TerminalPreLoadCheck::Absent,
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
                TerminalApprovalOutcome::LookupUnavailable | TerminalApprovalOutcome::NotHere => {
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
