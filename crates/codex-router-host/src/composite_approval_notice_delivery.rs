//! Route the id-only prompt. Only a real control route can report receipt.
//!
//! One shared assembly (`CompositeApprovalNoticeDeliveryPort::assemble`) backs both the
//! production Host (`new`) and integration tests (`composite_approval_notice_delivery_port_for_test`).
//!
//! Awake tiers run first under one exhaustive match over the saved program from
//! `credentials.sqlite`:
//! - `Claude`: Claude terminal only (never Codex)
//! - `Codex`: Codex only (never Claude terminal)
//! - `Cursor` | `Antigravity`: straight to the managed wake (neither terminal nor Codex)
//! - `None` (synthetic unit tests only): terminal first, then Codex
//!
//! A transient Claude terminal lookup failure (`LiveUnreadable`, unreadable folder, or > 5 s)
//! writes nothing (`TerminalApprovalOutcome::LookupUnavailable`, never `NotKnown`), keeps the
//! notice for a managed Claude Lead to retry on the wake's pauses, and re-checks the terminal
//! before every load (loading only when the terminal confirms `NotHere`).
use crate::{
    ExternalProviderSupervisor, LiveSessionOwnershipCheck,
    approval_notice_book::{NoticeBook, Submission},
    claude_peer_notice_delivery::{
        ClaudePeerMessageWriter, ClaudePeerTerminals, TerminalApprovalOutcome,
    },
    codex_app_server_notice_delivery::{CodexAppServerNoticeAdapter, CodexHostTextRoute},
    external_provider_supervisor::{
        ApprovalNoticeWakePort, ManagedApprovalNoticePort, NoticeCredentials, TerminalPreLoadCheck,
        WakeStartMode, single_notice_prompt,
    },
    host_push_delivery::HostPushDelivery,
    saved_session_program::{
        CentralTargetLookup as Lookup, ResolvedNoticeTarget, lookup_by_central_id,
    },
};
use claude_code_peer_messaging::ClaudeCodeSessionRegistry;
use collaboration_protocol::EndpointRef;
use futures_util::future::BoxFuture;
#[cfg(test)]
use lookup_by_central_id as credentials_lookup;
use router_clock::{RuntimeClock, timeout};
use std::{
    sync::{Arc, Weak},
    time::Duration,
};
use switchboard_credentials_store::StoredCredentialHarness;
use switchboard_message_custody::fallback_nudge::{
    FallbackNudgePort, WaitingFallbackBatch, WaitingFallbackPayload,
};
use switchboard_message_custody::recipient_sessions::{
    DeliveryKind, RecipientSessionDirectory, SavedDelivery,
};
use switchboard_message_system::approval_notice_driver::{
    ApprovalNoticeDelivery as Answer, ApprovalNoticeDeliveryPort, ApprovalRequestId,
    CentralSessionId,
};
use switchboard_session_store::ProviderOperationStore;
use tokio::sync::Mutex;
use workspace_ids::{MachineId, SessionRef};

#[path = "composite_approval_notice_wake_bridge.rs"]
mod wake_bridge;
use wake_bridge::CompositeWakeBridge;

const APPROVAL_TIER_WRITE_BUDGET: Duration = Duration::from_secs(5);

type CodexTier =
    Arc<dyn Fn(&MachineId, SessionRef, String) -> BoxFuture<'static, Answer> + Send + Sync>;
type TerminalCheck =
    Arc<dyn Fn(&MachineId, SessionRef) -> BoxFuture<'static, TerminalPreLoadCheck> + Send + Sync>;

/// Terminal tier: takes an explicit `on_before_write` callback invoked ONLY once a writable
/// terminal is found (so lookup timeouts/errors never mark `NoticeBook` as "perhaps told").
trait TerminalApprovalTier: Send + Sync {
    fn deliver<'a>(
        &'a self,
        machine: &'a MachineId,
        target: SessionRef,
        prompt: String,
        on_before_write: Box<dyn FnOnce() + Send + 'a>,
    ) -> BoxFuture<'a, TerminalApprovalOutcome>;
}

struct RealClaudeTerminalTier {
    registry: Arc<ClaudeCodeSessionRegistry>,
    writer: Arc<dyn ClaudePeerMessageWriter>,
    rex_enabled: bool,
    clock: Arc<dyn RuntimeClock>,
}

impl TerminalApprovalTier for RealClaudeTerminalTier {
    fn deliver<'a>(
        &'a self,
        machine: &'a MachineId,
        target: SessionRef,
        prompt: String,
        on_before_write: Box<dyn FnOnce() + Send + 'a>,
    ) -> BoxFuture<'a, TerminalApprovalOutcome> {
        let terminals = ClaudePeerTerminals {
            machine: machine.clone(),
            registry: self.registry.clone(),
            writer: self.writer.clone(),
            clock: self.clock.clone(),
        };
        let rex_enabled = self.rex_enabled;
        Box::pin(async move {
            terminals
                .approval_outcome(
                    &target,
                    &prompt,
                    rex_enabled,
                    APPROVAL_TIER_WRITE_BUDGET,
                    on_before_write,
                )
                .await
        })
    }
}

pub(super) struct ApprovalNoticeAssembly {
    pub(super) machine: Option<MachineId>,
    pub(super) credentials: NoticeCredentials,
    pub(super) codex_route: Arc<dyn CodexHostTextRoute>,
    pub(super) codex_endpoint: EndpointRef,
    pub(super) claude_sessions: Arc<ClaudeCodeSessionRegistry>,
    pub(super) claude_writer: Arc<dyn ClaudePeerMessageWriter>,
    pub(super) provider_supervisor: Option<Arc<ExternalProviderSupervisor>>,
    pub(super) provider_store: Option<Weak<Mutex<ProviderOperationStore>>>,
    pub(super) ownership: Option<Arc<dyn LiveSessionOwnershipCheck>>,
    pub(super) fallback: Option<Arc<dyn FallbackNudgePort>>,
    pub(super) clock: Arc<dyn RuntimeClock>,
    #[cfg(any(test, feature = "test-support"))]
    pub(super) pauses: Option<Arc<dyn crate::NoticeDeliveryPauses>>,
}

#[derive(Clone)]
pub(crate) struct CompositeApprovalNoticeDeliveryPort {
    book: NoticeBook,
    machine: Option<MachineId>,
    lookup: Lookup,
    managed: Option<Arc<dyn ManagedApprovalNoticePort>>,
    claude: Arc<dyn TerminalApprovalTier>,
    codex: CodexTier,
    fallback: Option<Arc<dyn FallbackNudgePort>>,
    clock: Arc<dyn RuntimeClock>,
}

async fn run_terminal_tier(
    machine: &MachineId,
    target: &SessionRef,
    prompt: &str,
    claude: &Arc<dyn TerminalApprovalTier>,
    submission: &mut Submission,
) -> TerminalApprovalOutcome {
    claude
        .deliver(
            machine,
            target.clone(),
            prompt.to_owned(),
            Box::new(|| submission.submitting()),
        )
        .await
}

async fn run_codex_tier(
    machine: &MachineId,
    target: &SessionRef,
    prompt: &str,
    codex: &CodexTier,
    submission: &mut Submission,
    clock: &dyn RuntimeClock,
) -> TerminalApprovalOutcome {
    submission.submitting();
    let write = codex(machine, target.clone(), prompt.to_owned());
    let answer = timeout(clock, APPROVAL_TIER_WRITE_BUDGET, write)
        .await
        .unwrap_or(Answer::NotKnown);
    if answer == Answer::NotHere {
        TerminalApprovalOutcome::NotHere
    } else {
        TerminalApprovalOutcome::Answered(answer)
    }
}

/// Shared awake-tier step used by both `deliver_notice` and `offer_awake_tiers` so their
/// program routing and order can never diverge.
async fn try_awake_tiers(
    machine: &MachineId,
    resolved: &ResolvedNoticeTarget,
    prompt: &str,
    claude: &Arc<dyn TerminalApprovalTier>,
    codex: &CodexTier,
    submission: &mut Submission,
    clock: &dyn RuntimeClock,
) -> TerminalApprovalOutcome {
    match resolved.program {
        Some(StoredCredentialHarness::Claude) => {
            run_terminal_tier(machine, &resolved.target, prompt, claude, submission).await
        }
        Some(StoredCredentialHarness::Codex) => {
            run_codex_tier(machine, &resolved.target, prompt, codex, submission, clock).await
        }
        Some(StoredCredentialHarness::Cursor | StoredCredentialHarness::Antigravity) => {
            TerminalApprovalOutcome::NotHere
        }
        None => {
            match run_terminal_tier(machine, &resolved.target, prompt, claude, submission).await {
                TerminalApprovalOutcome::NotHere => {
                    run_codex_tier(machine, &resolved.target, prompt, codex, submission, clock)
                        .await
                }
                outcome @ (TerminalApprovalOutcome::LookupUnavailable
                | TerminalApprovalOutcome::FallbackNudge
                | TerminalApprovalOutcome::Answered(_)) => outcome,
            }
        }
    }
}

impl CompositeApprovalNoticeDeliveryPort {
    pub(crate) fn new(
        machine: Option<MachineId>,
        credentials: NoticeCredentials,
        push: Arc<HostPushDelivery>,
    ) -> Self {
        Self::assemble(ApprovalNoticeAssembly {
            machine,
            credentials,
            codex_route: push.codex_route(),
            codex_endpoint: push.routes.codex_endpoint.clone(),
            claude_sessions: push.claude_sessions.clone(),
            claude_writer: push.routes.claude_peer_socket.clone(),
            provider_supervisor: push.provider_supervisor.clone(),
            provider_store: push.provider_store.clone(),
            ownership: push.ownership.clone(),
            fallback: push.fallback.clone(),
            clock: push.clock.clone(),
            #[cfg(any(test, feature = "test-support"))]
            pauses: None,
        })
        .with_codex_directory(push.directory.clone())
    }

    // NotHere normally permits a Rex nudge. A saved close must stop before fallback.
    fn with_codex_directory(mut self, directory: Arc<dyn RecipientSessionDirectory>) -> Self {
        let lookup = self.lookup;
        self.lookup = Arc::new(move |id| {
            let resolve = lookup(id);
            let directory = directory.clone();
            Box::pin(async move {
                let Some(row) = resolve.await? else {
                    return Ok(None);
                };
                if matches!(row.program, Some(StoredCredentialHarness::Codex)) {
                    let id = &row.target.session_id;
                    match directory.saved_delivery(id, DeliveryKind::Message).await {
                        SavedDelivery::Closed => return Ok(None),
                        SavedDelivery::Unavailable => return Err(()),
                        SavedDelivery::Unrestricted => {}
                    }
                }
                Ok(Some(row))
            })
        });
        self
    }

    pub(super) fn assemble(assembly: ApprovalNoticeAssembly) -> Self {
        let book = NoticeBook::default();
        let lookup = lookup_by_central_id(assembly.credentials.clone());
        let codex_route = assembly.codex_route;
        let codex_endpoint = assembly.codex_endpoint;
        let codex_clock = assembly.clock.clone();
        let codex: CodexTier = Arc::new(move |machine, target, prompt| {
            let adapter = CodexAppServerNoticeAdapter::new(
                codex_route.clone(),
                codex_endpoint.clone(),
                machine.clone(),
                codex_clock.clone(),
            );
            Box::pin(async move { adapter.approval(&target, prompt).await })
        });
        let claude: Arc<dyn TerminalApprovalTier> = Arc::new(RealClaudeTerminalTier {
            registry: assembly.claude_sessions.clone(),
            writer: assembly.claude_writer.clone(),
            rex_enabled: assembly.fallback.is_some(),
            clock: assembly.clock.clone(),
        });
        let check_registry = assembly.claude_sessions;
        let check_writer = assembly.claude_writer;
        let check_clock = assembly.clock.clone();
        let claude_check: TerminalCheck = Arc::new(move |machine, target| {
            let terminals = ClaudePeerTerminals {
                machine: machine.clone(),
                registry: check_registry.clone(),
                writer: check_writer.clone(),
                clock: check_clock.clone(),
            };
            Box::pin(async move {
                terminals
                    .check_before_load(&target, APPROVAL_TIER_WRITE_BUDGET)
                    .await
            })
        });
        let fallback = assembly.fallback;
        let clock = assembly.clock;
        let machine = assembly.machine;
        let managed = assembly.provider_supervisor.map(|supervisor| {
            let wake = assembly
                .provider_store
                .zip(assembly.ownership)
                .map(|(store, ownership)| {
                    Arc::new(CompositeWakeBridge {
                        supervisor: supervisor.clone(),
                        store,
                        ownership,
                        book: book.clone(),
                        machine: machine.clone(),
                        lookup: lookup.clone(),
                        claude: claude.clone(),
                        claude_check: claude_check.clone(),
                        codex: codex.clone(),
                        fallback: fallback.clone(),
                        clock: clock.clone(),
                    }) as Arc<dyn ApprovalNoticeWakePort>
                });
            #[cfg(any(test, feature = "test-support"))]
            {
                supervisor.approval_notice_delivery_port_with_wake_and_pauses(
                    assembly.credentials,
                    book.clone(),
                    wake,
                    assembly.pauses,
                )
            }
            #[cfg(not(any(test, feature = "test-support")))]
            {
                supervisor.approval_notice_delivery_port(assembly.credentials, book.clone(), wake)
            }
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
            let (wake_mode, lookup_unavailable) = match awake {
                TerminalApprovalOutcome::Answered(answer) => return submission.finish(answer),
                TerminalApprovalOutcome::FallbackNudge => (None, false),
                TerminalApprovalOutcome::LookupUnavailable => {
                    (Some(WakeStartMode::WaitAfterTransientLookup), true)
                }
                TerminalApprovalOutcome::NotHere => (Some(WakeStartMode::LoadNow), false),
            };
            submission.prevented();
            if let Some(mode) = wake_mode
                && let Some(managed) = &routes.managed
            {
                let woken = managed
                    .wake_if_managed(session.clone(), request_id.clone(), mode)
                    .await;
                if woken != Answer::NotHere {
                    return submission.finish(woken);
                }
            }
            if lookup_unavailable {
                return submission.finish(Answer::Failed);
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

#[cfg(any(test, feature = "test-support"))]
#[path = "composite_approval_notice_test_assembly.rs"]
mod test_assembly;
#[cfg(any(test, feature = "test-support"))]
pub use test_assembly::{
    CompositeApprovalNoticeTestConfig, attach_single_antigravity_profile_for_test,
    composite_approval_notice_delivery_port_for_test,
};

#[cfg(test)]
#[path = "composite_approval_notice_delivery_test.rs"]
mod tests;
