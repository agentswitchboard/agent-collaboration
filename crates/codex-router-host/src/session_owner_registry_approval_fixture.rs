//! Shared deterministic test fixture for `session_owner_registry_approval_test.rs`.

use super::*;
use approval_request_protocol::{
    ApprovalWindow, CentralTime, Raise, RaiseReceipt, RaiseReply, RegisterRunReply, StopRequest,
};
use provider_session_machines::{
    session_lifecycle_machine::LoadAttempt,
    session_owner::{
        EffectOutcome, OwnerEffect, OwnerEvent, PublicationBatch, PublicationResult,
        RestoreLoadReadback, RestorePreparation, RestoredMode, RunAttempt, SessionOwnerReply,
        SessionStoreRequest, SessionStoreResult, SessionWireRequest, SessionWireResult,
        WireOutcome,
    },
};
use std::collections::HashMap;
use std::sync::PoisonError;
use switchboard_approval_custody::{
    ApprovalCustodyService, ApprovalIdMint, ApprovalLinkPort, ApprovalSessionRecordPort,
    CallAttempt, CallKey, DialAttempt, LinkAttempt, LinkAttemptDisposition, LinkCallAnswer,
    LinkDispatch, RunAuthority, RunGateEvent,
};
use switchboard_approval_ports::{
    ApprovalCustodyPort, ApprovalHarnessPort, HarnessApprovalValues, LocalSessionBindingId,
    MacWaitCause, ReplyHandoverKind, ReplyKind, ReplySubmissionKind, ReplySubmissionOutcome,
    SessionBindingCustodyPort, StartedReplySubmission, UnstartedWaitRelease, WaitBindingRevocation,
    WaitReleaseKind, WaitReleaseOutcome, WaitingRequestId, approval_value_builders,
};
use switchboard_harness_controller::session_owner_task::{
    OwnerCallerWakes, OwnerCompletionPort, OwnerTaskError, SessionOwnerPorts,
};
use tokio::sync::{Notify, oneshot};
use workspace_ids::{ApprovalRequestId, CentralSessionId, RouterRunId};

pub(super) struct RecordingHarness {
    values: Arc<HarnessApprovalValues>,
    timeline: Arc<Mutex<Vec<String>>>,
    started_replies: Mutex<Vec<&'static str>>,
    active_bindings: Mutex<HashMap<String, LocalSessionBindingId>>,
    active_waits: Mutex<Vec<(String, ApprovalRunKey, WaitingRequestId)>>,
}

#[derive(Clone)]
pub(super) struct SharedHarness(pub(super) Arc<RecordingHarness>);

impl RecordingHarness {
    pub(super) fn new(
        values: Arc<HarnessApprovalValues>,
        timeline: Arc<Mutex<Vec<String>>>,
    ) -> Self {
        Self {
            values,
            timeline,
            started_replies: Mutex::new(Vec::new()),
            active_bindings: Mutex::new(HashMap::new()),
            active_waits: Mutex::new(Vec::new()),
        }
    }

    pub(super) fn register_wait(
        &self,
        session_id: String,
        run: ApprovalRunKey,
        wait_id: WaitingRequestId,
    ) {
        self.active_waits
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((session_id, run, wait_id));
    }

    pub(super) fn take_waits(
        &self,
        session_id: &str,
        run: ApprovalRunKey,
    ) -> Vec<WaitingRequestId> {
        let mut waits = self
            .active_waits
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let mut matched = Vec::new();
        let mut idx = 0;
        while idx < waits.len() {
            if waits[idx].0 == session_id && waits[idx].1 == run {
                matched.push(waits.swap_remove(idx).2);
            } else {
                idx += 1;
            }
        }
        matched
    }

    fn record(&self, event: &str) {
        self.timeline
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(event.to_owned());
    }

    pub(super) fn register_binding(&self, session_id: String, binding: LocalSessionBindingId) {
        self.active_bindings
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(session_id, binding);
        self.record("harness_bind");
    }

    pub(super) fn retire_binding(&self, session_id: &str, binding: &LocalSessionBindingId) {
        let mut map = self
            .active_bindings
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if map.get(session_id) == Some(binding) {
            map.remove(session_id);
        }
        self.record("harness_retire");
    }

    pub(super) fn binding_for(&self, session_id: &str) -> Option<LocalSessionBindingId> {
        self.active_bindings
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(session_id)
            .cloned()
    }

    pub(super) fn started_replies(&self) -> Vec<&'static str> {
        self.started_replies
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl ApprovalHarnessPort for SharedHarness {
    fn submit_started_reply(&self, submission: StartedReplySubmission) -> ReplySubmissionOutcome {
        let (_waiting_request, reply) = submission.into_parts();
        let label = match reply.into_kind() {
            ReplyKind::LocalRefusal(_) => "local_refusal",
            ReplyKind::CentralEnding(_) => "central_ending",
        };
        self.0
            .started_replies
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(label);
        self.0.record("harness_submit_reply");
        self.0
            .values
            .reply_submission_outcome(ReplySubmissionKind::Handover(
                ReplyHandoverKind::HandedToConnection,
            ))
    }

    fn revoke_wait_binding(&self, _revocation: WaitBindingRevocation) {
        self.0.record("harness_revoke_wait");
    }

    fn release_unstarted_wait(&self, _release: UnstartedWaitRelease) -> WaitReleaseOutcome {
        self.0.record("harness_release_unstarted");
        self.0
            .values
            .wait_release_outcome(WaitReleaseKind::ReleasedWithoutReply)
    }
}

#[derive(Default)]
pub(super) struct RecordingLink {
    pub(super) raises: Mutex<Vec<Raise>>,
    pub(super) stops: Mutex<Vec<StopRequest>>,
}

#[derive(Clone)]
pub(super) struct SharedLink(pub(super) Arc<RecordingLink>, Arc<dyn RuntimeClock>);

impl ApprovalLinkPort for SharedLink {
    fn retry_now(&self) -> router_clock::ClockInstant {
        self.1.monotonic_now()
    }
    type Enrollment = u64;
    type Connection = u64;

    fn send_raise(
        &self,
        _waiting_request: WaitingRequestId,
        _authority: RunAuthority<u64>,
        _call: CallKey<u64>,
        request: Raise,
    ) -> LinkDispatch {
        let raised_at =
            CentralTime::from_timestamp_secs(1_700_000_000).unwrap_or(chrono::DateTime::UNIX_EPOCH);
        let Ok(window) = ApprovalWindow::from_first_save(raised_at) else {
            return LinkDispatch::InFlight;
        };
        let receipt = RaiseReceipt {
            request_id: request.request_id().clone(),
            window,
        };
        self.0
            .raises
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(request);
        LinkDispatch::Immediate(LinkAttemptDisposition::Answered(LinkCallAnswer::Raise(
            RaiseReply::Receipt { receipt },
        )))
    }

    fn send_stop(
        &self,
        _waiting_request: WaitingRequestId,
        _authority: RunAuthority<u64>,
        _call: CallKey<u64>,
        request: StopRequest,
    ) -> LinkDispatch {
        self.0
            .stops
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(request);
        LinkDispatch::InFlight
    }

    fn retire_connection(&self, _link: LinkAttempt<u64>) {}
}

pub(super) struct FixedSessionRecord(pub(super) CentralSessionId);

/// The session log as this fixture's custody sees it: every wait's record is forced at once.
#[derive(Default)]
struct ImmediatelyForcedWaits {
    custody: std::sync::OnceLock<
        std::sync::Weak<dyn switchboard_approval_custody::ApprovalWaitForceCallbacks>,
    >,
}

impl switchboard_approval_custody::ApprovalWaitLogPort<SessionRef> for ImmediatelyForcedWaits {
    fn force_wait_open(&self, open: switchboard_approval_custody::WaitLogOpen<SessionRef>) {
        if let Some(custody) = self.custody.get().and_then(std::sync::Weak::upgrade) {
            custody.on_wait_forced(
                &open.waiting_request,
                switchboard_approval_custody::WaitForceOutcome::Forced {
                    durable_ref: open.private_ref.to_string(),
                },
            );
        }
    }

    fn record_wait_closed(&self, _close: switchboard_approval_custody::WaitLogClose) {}
}

impl ApprovalSessionRecordPort for FixedSessionRecord {
    type ManagedAssociation = SessionRef;

    fn central_session_id(&self, _association: &SessionRef) -> Option<CentralSessionId> {
        Some(self.0.clone())
    }
}

pub(super) struct FixedIdMint(pub(super) ApprovalRequestId);

impl ApprovalIdMint for FixedIdMint {
    fn mint_request_id(&self) -> ApprovalRequestId {
        self.0.clone()
    }
}

pub(super) struct BarrierClosePorts {
    pub(super) timeline: Arc<Mutex<Vec<String>>>,
    pub(super) hold_restore_wire: bool,
    pub(super) restore_wire_seen: Option<oneshot::Sender<RunAttempt<LoadAttempt>>>,
    pub(super) close_record_terminal_seen: Option<oneshot::Sender<()>>,
    pub(super) release_close_record_terminal: Arc<Notify>,
    pub(super) close_finished_tx: Option<oneshot::Sender<()>>,
}

impl SessionOwnerPorts for BarrierClosePorts {
    fn execute(
        &mut self,
        address: OwnerAddress,
        effect: OwnerEffect,
        completions: &OwnerCompletionPort,
        _caller_wakes: &mut OwnerCallerWakes,
    ) -> Result<Option<OwnerEvent>, OwnerTaskError> {
        match effect {
            OwnerEffect::Publish(
                PublicationBatch::Commit { id, .. } | PublicationBatch::Rebase { id, .. },
            ) => Ok(Some(OwnerEvent::Publication(PublicationResult::Applied(
                id,
            )))),
            OwnerEffect::Store(SessionStoreRequest::ReadRestoreSetup(run)) => {
                Ok(Some(OwnerEvent::Store(SessionStoreResult::RestoreSetup {
                    run,
                    outcome: EffectOutcome::Applied,
                })))
            }
            OwnerEffect::Wire(SessionWireRequest::Restore { run, .. }) => {
                if let Some(tx) = self.restore_wire_seen.take() {
                    let _ = tx.send(run);
                }
                if self.hold_restore_wire {
                    return Ok(None);
                }
                Ok(Some(OwnerEvent::Wire(SessionWireResult::Restore {
                    run,
                    replay: Some(switchboard_harness_contracts::ReplayCompleteness::Complete),
                    outcome: WireOutcome::Confirmed(RestoreLoadReadback {
                        model: None,
                        effort: None,
                        fast_fallback_application: None,
                        catalogue: Arc::default(),
                        router_auto_requested: false,
                        mode: RestoredMode::Observed,
                        fast_on: None,
                    }),
                })))
            }
            OwnerEffect::PrepareHost { run, .. } => {
                let route_ready = completions.reserve(address)?;
                route_ready.send(OwnerEvent::Prepare(RestorePreparation::RouteReady(run)));
                Ok(Some(OwnerEvent::Prepare(RestorePreparation::HostReady {
                    run,
                    capabilities: session_event_model::CapabilityReport::default(),
                    settings: session_event_model::SessionSettings::default(),
                    observed: BTreeMap::new(),
                })))
            }
            OwnerEffect::ActivateRestored { run, .. } => {
                Ok(Some(OwnerEvent::Prepare(RestorePreparation::Activation {
                    run,
                    result: Ok(()),
                })))
            }
            OwnerEffect::Wire(SessionWireRequest::Close(run)) => {
                Ok(Some(OwnerEvent::Wire(SessionWireResult::Close {
                    run,
                    outcome: WireOutcome::Confirmed(()),
                })))
            }
            OwnerEffect::CallbackMembership(
                switchboard_harness_contracts::TurnMembership::Retire(_),
            ) => {
                self.timeline
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push("callback_membership_retire".to_owned());
                Ok(None)
            }
            OwnerEffect::Store(SessionStoreRequest::RecordTerminal { write, reply }) => {
                if !matches!(*reply, SessionOwnerReply::CloseFinished { .. }) {
                    return Ok(Some(OwnerEvent::Store(SessionStoreResult::Terminal {
                        write,
                        outcome: EffectOutcome::Applied,
                    })));
                }
                self.timeline
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push("close_record_terminal_started".to_owned());
                if let Some(tx) = self.close_record_terminal_seen.take() {
                    let _ = tx.send(());
                }
                let completion = completions.reserve(address)?;
                let gate = Arc::clone(&self.release_close_record_terminal);
                tokio::spawn(async move {
                    gate.notified().await;
                    completion.send(OwnerEvent::Store(SessionStoreResult::Terminal {
                        write,
                        outcome: EffectOutcome::Applied,
                    }));
                });
                Ok(None)
            }
            OwnerEffect::Reply(SessionOwnerReply::CloseFinished { .. }) => {
                if let Some(tx) = self.close_finished_tx.take() {
                    let _ = tx.send(());
                }
                Ok(None)
            }
            _ => Ok(None),
        }
    }
}

pub(super) type TestCustodyService =
    ApprovalCustodyService<SharedHarness, SharedLink, FixedSessionRecord, FixedIdMint>;

pub(super) struct CustodyRig {
    pub(super) custody: Arc<TestCustodyService>,
    pub(super) harness: Arc<RecordingHarness>,
    pub(super) link: Arc<RecordingLink>,
    pub(super) bindings: SessionOwnerApprovalBindings<SessionRef, ApprovalRunKey>,
    pub(super) harness_values: Arc<HarnessApprovalValues>,
    pub(super) authority: RunAuthority<u64>,
    pub(super) link_attempt: LinkAttempt<u64>,
}

pub(super) fn build_custody_and_bindings(
    clock: Arc<dyn RuntimeClock>,
    timeline: Arc<Mutex<Vec<String>>>,
) -> Result<CustodyRig, String> {
    let (harness_values, custody_values, owner_values) = approval_value_builders();
    let harness_values = Arc::new(harness_values);
    let harness = Arc::new(RecordingHarness::new(
        Arc::clone(&harness_values),
        Arc::clone(&timeline),
    ));
    let link = Arc::new(RecordingLink::default());
    let router_run = RouterRunId::try_from("01900000-0000-7000-8000-00000000bb03".to_owned())
        .map_err(|err| format!("run: {err}"))?;
    let central_session =
        CentralSessionId::try_from("01900000-0000-7000-8000-00000000bb04".to_owned())
            .map_err(|err| format!("session: {err}"))?;
    let request_id = ApprovalRequestId::try_from("01900000-0000-7000-8000-00000000bb05".to_owned())
        .map_err(|err| format!("request: {err}"))?;

    let authority = RunAuthority {
        enrollment: 1,
        router_run,
    };
    let wait_log = Arc::new(ImmediatelyForcedWaits::default());
    let custody = Arc::new(ApprovalCustodyService::new(
        authority.clone(),
        custody_values,
        SharedHarness(Arc::clone(&harness)),
        SharedLink(Arc::clone(&link), clock.clone()),
        FixedSessionRecord(central_session),
        FixedIdMint(request_id),
        Arc::clone(&wait_log)
            as Arc<dyn switchboard_approval_custody::ApprovalWaitLogPort<SessionRef>>,
    ));
    let force_callbacks: Arc<dyn switchboard_approval_custody::ApprovalWaitForceCallbacks> =
        custody.clone();
    let _attached = wait_log.custody.set(Arc::downgrade(&force_callbacks));
    let link_attempt = LinkAttempt {
        connection: 1,
        dial: DialAttempt::new(1),
    };
    let call = CallKey {
        link: link_attempt.clone(),
        attempt: CallAttempt::new(1),
    };
    for event in [
        RunGateEvent::DialStarted {
            link: link_attempt.clone(),
        },
        RunGateEvent::Welcome {
            authority: authority.clone(),
            link: link_attempt.clone(),
        },
        RunGateEvent::PublishRegistration { call: call.clone() },
        RunGateEvent::RegistrationReply {
            call,
            reply: RegisterRunReply::Registered {},
        },
    ] {
        if !custody.on_run_gate_event(event) {
            return Err("run gate rejected setup event".to_owned());
        }
    }

    let bind_harness = Arc::clone(&harness);
    let retire_harness = Arc::clone(&harness);
    let close_harness = Arc::clone(&harness);
    let close_custody = Arc::clone(&custody);
    let close_values = Arc::clone(&harness_values);
    let binding_port: Arc<
        dyn SessionBindingCustodyPort<ManagedAssociation = SessionRef> + Send + Sync,
    > = custody.clone();
    let bindings = SessionOwnerApprovalBindings::with_close_notifier(
        binding_port,
        Arc::new(owner_values),
        clock,
        move |session_id, binding| bind_harness.register_binding(session_id, binding),
        move |session_id, binding| retire_harness.retire_binding(session_id, binding),
        move |session_id, &(incarnation, generation)| {
            for wait_id in close_harness.take_waits(session_id, (incarnation, generation)) {
                close_custody
                    .wait_ended(close_values.wait_ended(wait_id, MacWaitCause::SessionClosed));
            }
        },
    );
    Ok(CustodyRig {
        custody,
        harness,
        link,
        bindings,
        harness_values,
        authority,
        link_attempt,
    })
}
