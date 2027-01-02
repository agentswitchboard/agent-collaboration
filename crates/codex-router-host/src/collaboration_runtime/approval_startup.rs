//! Pure Host startup composition for Mac approval custody (R004: construction and injection only).

use std::sync::{
    Arc, OnceLock, Weak,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

use acp_client_runtime::approval_bridge::{AcpApprovalCustodyAttachment, AcpApprovalHarness};
use claude_sdk_harness::{ClaudeSdkApprovalAttachment, ClaudeSdkApprovalHarness};
use codex_acp_adapter::{CodexApprovalAttachment, CodexApprovalHarness};
use collaboration_protocol::SessionRef;
use router_clock::RuntimeClock;
use switchboard_approval_custody::{
    ApprovalCustodyLinkCallbacks, ApprovalCustodyService, ApprovalWaitForceCallbacks,
    ApprovalWaitLogPort, ClockApprovalIdMint, SessionOwnerApprovalBindings, WaitForceOutcome,
    WaitLogClose, WaitLogLink, WaitLogOpen,
};
use switchboard_approval_ports::{
    ApprovalCustodyPort, ApprovalHarnessPort, ReplySubmissionOutcome, SessionBindingCustodyPort,
    SessionOwnerApprovalValues, StartedReplySubmission, UnstartedWaitRelease,
    WaitBindingRevocation, WaitReleaseOutcome, WaitingRequestId, approval_value_builders,
};
use switchboard_message_system::{ApprovalLinkBridge, WorkLinkEnrollment};
use switchboard_session_events::{ApprovalWaitRecord, SessionLogCommitFailure, SessionLogWriter};
use switchboard_session_registration::ApprovalSessionRecord;
use tokio_util::task::TaskTracker;

/// Composed handles handed once at startup to the message system and provider supervisor.
pub struct ComposedApprovalCore {
    pub codex_harness: codex_app_server_harness::runtime::ApprovalAttachment,
    pub codex_attachment: CodexApprovalAttachment,
    pub link_bridge: ApprovalLinkBridge,
    pub claude_sdk_attachment: ClaudeSdkApprovalAttachment,
    pub acp_attachment: AcpApprovalCustodyAttachment,
    pub session_binding_port:
        Arc<dyn SessionBindingCustodyPort<ManagedAssociation = SessionRef> + Send + Sync>,
    pub owner_values: Arc<SessionOwnerApprovalValues>,
}

#[derive(Clone)]
struct ApprovalHarnesses {
    codex_harness: Arc<codex_app_server_harness::CodexApprovalHarness>,
    claude_sdk: Arc<ClaudeSdkApprovalHarness>,
    acp: Arc<AcpApprovalHarness>,
    codex: Arc<CodexApprovalHarness>,
}

impl ApprovalHarnesses {
    fn owner(&self, wait: &WaitingRequestId) -> &dyn ApprovalHarnessPort {
        if self.claude_sdk.owns_wait(wait) {
            self.claude_sdk.as_ref()
        } else if self.codex_harness.owns_wait(wait) {
            self.codex_harness.as_ref()
        } else if self.codex.owns_wait(wait) {
            self.codex.as_ref()
        } else {
            self.acp.as_ref()
        }
    }
}

impl ApprovalHarnessPort for ApprovalHarnesses {
    fn submit_started_reply(&self, submission: StartedReplySubmission) -> ReplySubmissionOutcome {
        self.owner(submission.waiting_request())
            .submit_started_reply(submission)
    }

    fn revoke_wait_binding(&self, revocation: WaitBindingRevocation) {
        self.owner(revocation.waiting_request())
            .revoke_wait_binding(revocation);
    }

    fn release_unstarted_wait(&self, release: UnstartedWaitRelease) -> WaitReleaseOutcome {
        self.owner(release.waiting_request())
            .release_unstarted_wait(release)
    }
}

/// Approval custody's session-log work as the Host owns it: every force and close runs as one
/// of its tasks, and a clean stop finishes them all before the session log stops.
#[derive(Clone, Default)]
pub struct ApprovalLogEffects {
    // Custody outlives live publication. Only an active log effect may retain the hub and its store.
    live_hub: Weak<switchboard_session_events::ProviderSessionEventHub>,
    tasks: TaskTracker,
    custody: Arc<OnceLock<Weak<dyn ApprovalWaitForceCallbacks>>>,
    closes: Arc<UnsavedCloses>,
}

/// The closes no retry will save, for the clean stop's outcome.
#[derive(Default)]
struct UnsavedCloses {
    /// Set once the clean stop makes its one retry: from then on a close custody keeps is not
    /// saved again before the writer stops.
    final_retry_started: AtomicBool,
    left_open: AtomicUsize,
}

impl UnsavedCloses {
    fn not_saved(&self, kept_for_retry: bool) {
        if !kept_for_retry || self.final_retry_started.load(Ordering::Acquire) {
            self.left_open.fetch_add(1, Ordering::AcqRel);
        }
    }
}

/// The clean stop ended with waits whose ordinary close the log never saved. Each stays open
/// in the log until the next start's repair closes it as interrupted.
#[derive(Debug, thiserror::Error)]
#[error(
    "{left_open} approval wait close(s) were not saved before the session log stopped; the next \
     start closes those waits as interrupted"
)]
pub(crate) struct ApprovalClosesNotSaved {
    pub(crate) left_open: usize,
}

impl ApprovalLogEffects {
    pub(super) fn with_live_hub(
        mut self,
        hub: Option<Arc<switchboard_session_events::ProviderSessionEventHub>>,
    ) -> Self {
        self.live_hub = hub.as_ref().map(Arc::downgrade).unwrap_or_default();
        self
    }
    /// Runs one force or close as a task the Host waits for; never a detached task.
    pub(crate) fn spawn(&self, task: impl Future<Output = ()> + Send + 'static) {
        self.tasks.spawn(task);
    }

    /// Saves one wait's close as a task the Host waits for. A close the log could not save is
    /// handed to custody to keep and retry with its next step. A close no retry will save is
    /// counted for the clean stop: custody has ended, the log refused it for any reason but the
    /// wait already being closed, the writer has stopped, or the stop's final retry failed.
    pub(crate) fn save_wait_close(&self, session_log: Arc<SessionLogWriter>, close: WaitLogClose) {
        let custody = self.custody();
        let closes = Arc::clone(&self.closes);
        let hub = self.live_hub.upgrade();
        self.spawn(async move {
            let record = wait_record(close.private_ref.to_string(), &close.link);
            let kept_for_retry = match session_log.record_wait_closed(record).await {
                Ok(key) => {
                    if let Some(hub) = hub
                        && let Some(board) = key.as_ref().and_then(switchboard_session_events::hub_session_for_log_key)
                    {
                        hub.mark_approval_wait_closed(&board, &close.private_ref.to_string()).await;
                    }
                    return;
                }
                // Not saved (busy, full, still recovering): custody keeps the close and asks
                // again with its next step.
                Err(SessionLogCommitFailure::NotSaved(reason)) => {
                    match custody.and_then(|custody| custody.upgrade()) {
                        Some(custody) => {
                            custody.on_wait_close_not_saved(close);
                            true
                        }
                        None => {
                            tracing::warn!(
                                ?reason,
                                "an approval wait's close was not saved and custody has ended"
                            );
                            false
                        }
                    }
                }
                Err(failure) => {
                    tracing::warn!(%failure, "the session log did not take an approval wait's close");
                    false
                }
            };
            closes.not_saved(kept_for_retry);
        });
    }

    /// Names the custody whose kept closes a clean stop retries; set once, at composition.
    pub(crate) fn attach_custody(&self, custody: Weak<dyn ApprovalWaitForceCallbacks>) {
        let _attached = self.custody.set(custody);
    }

    fn custody(&self) -> Option<Weak<dyn ApprovalWaitForceCallbacks>> {
        self.custody.get().cloned()
    }

    /// A strong hold on custody for the Host's clean stop. The provider sessions and the
    /// message system that otherwise own custody stop first; this keeps it alive until
    /// [`Self::finish`] has asked it to retry.
    pub(crate) fn keep_custody(&self) -> Option<Arc<dyn ApprovalWaitForceCallbacks>> {
        self.custody().and_then(|custody| custody.upgrade())
    }

    /// The clean stop, in order:
    /// 1. every force and close already started settles; one whose save fails now is kept by
    ///    custody (it otherwise waits for a custody step that may never come);
    /// 2. custody hands the log every close it keeps, once;
    /// 3. that retry settles.
    ///
    /// Fails when any close was left unsaved with no retry to come, its wait still open.
    pub(crate) async fn finish(&self) -> Result<(), ApprovalClosesNotSaved> {
        self.tasks.close();
        self.tasks.wait().await;
        self.tasks.reopen();
        self.closes
            .final_retry_started
            .store(true, Ordering::Release);
        if let Some(custody) = self.keep_custody() {
            custody.retry_unsaved_log_work();
        }
        self.tasks.close();
        self.tasks.wait().await;
        match self.closes.left_open.load(Ordering::Acquire) {
            0 => Ok(()),
            left_open => Err(ApprovalClosesNotSaved { left_open }),
        }
    }
}

/// Constructs Mac approval custody, splitting builder tokens exclusively to their owners.
/// Custody forces each wait's record into the Router's one session log before the link is
/// offered the wait (R49). Each force and close runs as a task of `log_effects`, which the
/// Host finishes before it stops the writer.
pub fn compose_approval_core(
    clock: Arc<dyn RuntimeClock>,
    session_record: ApprovalSessionRecord,
    session_log: Arc<SessionLogWriter>,
    log_effects: ApprovalLogEffects,
) -> ComposedApprovalCore {
    let (harness_values, custody_values, owner_values) = approval_value_builders();
    let harness_values = Arc::new(harness_values);
    let owner_values = Arc::new(owner_values);
    let harness = Arc::new(AcpApprovalHarness::new(Arc::clone(&harness_values)));
    let claude_sdk = Arc::new(ClaudeSdkApprovalHarness::new(approval_value_builders().0));
    let codex_harness = Arc::new(codex_app_server_harness::CodexApprovalHarness::new(
        harness_values.clone(),
    ));
    let codex = Arc::new(CodexApprovalHarness::new(harness_values.clone()));
    let link_bridge = ApprovalLinkBridge::new(Arc::clone(&clock));
    let id_mint = ClockApprovalIdMint::new(Arc::clone(&clock));
    let wait_log = Arc::new(SessionLogApprovalWaits {
        session_log,
        log_effects,
    });

    let custody = Arc::new(ApprovalCustodyService::new_awaiting_authority(
        custody_values,
        ApprovalHarnesses {
            codex_harness: codex_harness.clone(),
            claude_sdk: claude_sdk.clone(),
            acp: harness.clone(),
            codex: codex.clone(),
        },
        link_bridge.clone(),
        session_record,
        id_mint,
        Arc::clone(&wait_log) as Arc<dyn ApprovalWaitLogPort<SessionRef>>,
    ));
    let link_callbacks: Arc<dyn ApprovalCustodyLinkCallbacks<WorkLinkEnrollment, u64>> =
        custody.clone();
    link_bridge.attach_callbacks(Arc::downgrade(&link_callbacks));
    let force_callbacks: Arc<dyn ApprovalWaitForceCallbacks> = custody.clone();
    wait_log
        .log_effects
        .attach_custody(Arc::downgrade(&force_callbacks));

    let custody_port: Arc<dyn ApprovalCustodyPort + Send + Sync> = custody.clone();
    let register = codex.clone();
    let retire = codex.clone();
    let bindings = SessionOwnerApprovalBindings::new(
        custody.clone(),
        owner_values.clone(),
        clock.clone(),
        move |thread, binding| register.register_binding(thread, binding),
        move |thread, binding| retire.retire_binding(thread, binding),
    );
    let closing = bindings.clone();
    let codex_attachment = CodexApprovalAttachment::new(
        codex,
        custody_port.clone(),
        clock.clone(),
        move |session, thread, run| bindings.bind_session_run(session, thread, run),
        move |session, thread, run| {
            closing.retire_session_run(session, thread, &run);
        },
    );
    let claude_sdk_attachment = ClaudeSdkApprovalAttachment {
        harness: claude_sdk,
        custody: custody_port.clone(),
        router_tools: Default::default(),
    };
    let codex_harness = codex_app_server_harness::runtime::ApprovalAttachment {
        harness: codex_harness,
        custody: custody_port.clone(),
    };
    let acp_attachment =
        AcpApprovalCustodyAttachment::new(custody_port, harness, harness_values, clock);

    ComposedApprovalCore {
        codex_harness,
        claude_sdk_attachment,
        codex_attachment,
        link_bridge,
        acp_attachment,
        session_binding_port: custody,
        owner_values,
    }
}

/// Wires custody's wait-log port to the session log's writer.
struct SessionLogApprovalWaits {
    session_log: Arc<SessionLogWriter>,
    /// Owns every force and close in flight, and custody's callbacks.
    log_effects: ApprovalLogEffects,
}

impl ApprovalWaitLogPort<SessionRef> for SessionLogApprovalWaits {
    fn force_wait_open(&self, open: WaitLogOpen<SessionRef>) {
        let session_log = Arc::clone(&self.session_log);
        let custody = self.log_effects.custody();
        let hub = self.log_effects.live_hub.upgrade();
        let board = collaboration_protocol::ProviderIdentity::session_to_board(&open.session);
        self.log_effects.spawn(async move {
            let outcome = match board {
                Ok(board) => match session_log
                    .force_wait_open(
                        switchboard_session_events::session_log_input(&board),
                        wait_record(open.private_ref.to_string(), &open.link),
                        open.router_run.to_string(),
                    )
                    .await
                {
                    Err(_) => WaitForceOutcome::NotSaved,
                    Ok(event_id) => {
                        if let Some(hub) = hub {
                            hub.mark_approval_wait_opened(&board, open.private_ref.to_string())
                                .await;
                        }
                        WaitForceOutcome::Forced {
                            durable_ref: event_id.as_str().to_owned(),
                        }
                    }
                },
                Err(_) => WaitForceOutcome::NotSaved,
            };
            if let Some(custody) = custody.and_then(|custody| custody.upgrade()) {
                custody.on_wait_forced(&open.waiting_request, outcome);
            }
        });
    }

    fn record_wait_closed(&self, close: WaitLogClose) {
        self.log_effects
            .save_wait_close(Arc::clone(&self.session_log), close);
    }
}

/// The log's record of a wait from custody's link. A turn or item the log cannot name is
/// left out rather than guessed.
fn wait_record(private_ref: String, link: &WaitLogLink) -> ApprovalWaitRecord {
    ApprovalWaitRecord {
        private_ref,
        turn_id: link.turn_id.parse().ok(),
        item_id: link.item_id.as_deref().and_then(|id| id.parse().ok()),
    }
}
