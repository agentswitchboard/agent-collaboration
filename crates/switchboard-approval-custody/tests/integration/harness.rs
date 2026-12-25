//! Deterministic scripted link, harness, session record, and observer for V11 custody proofs.

use std::{
    collections::HashMap,
    num::NonZeroU64,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
};

use approval_request_protocol::{
    ApprovalOffer, ApprovalWindow, CentralTime, DecidedBy, DeliverEndingRequest, Ending, Label,
    OfferedOption, OfferedOptionId, OfferedOptions, OptionEffect, OptionLifetime, ProviderAnswer,
    Raise, RaiseReceipt, RegisterRunReply, RegisterRunRequest, StopRequest, Title,
};
use switchboard_approval_custody::{
    ApprovalCustodyService, ApprovalIdMint, ApprovalLinkPort, ApprovalSessionRecordPort,
    ApprovalWaitForceCallbacks, ApprovalWaitLogPort, CallAttempt, CallKey, CustodyObserver,
    DialAttempt, LinkAttempt, LinkDispatch, RecordedEndingConflict, RunAuthority, RunGateEvent,
    WaitForceOutcome, WaitLogClose, WaitLogLink, WaitLogOpen, WriterOutcome,
};
use switchboard_approval_ports::{
    ApprovalAsk, ApprovalHarnessPort, ApprovalScope, ApprovalTurnId, HarnessApprovalValues,
    LocalSessionBindingId, ProviderAskOffer, ReplyHandoverKind, ReplyKind, ReplySubmissionKind,
    ReplySubmissionOutcome, SessionBindingCustodyPort, SessionOwnerApprovalValues,
    StartedReplySubmission, UnstartedWaitRelease, WaitBindingRevocation, WaitReleaseKind,
    WaitReleaseOutcome, WaitingRequestId, approval_value_builders,
};
use workspace_ids::{ApprovalRequestId, CentralSessionId, RequestId, RouterRunId};

pub fn uuid_v7(counter: u64) -> String {
    format!("01900000-0000-7000-8000-{counter:012x}")
}

pub fn router_run(counter: u64) -> RouterRunId {
    uuid_v7(counter).parse().expect("valid RouterRunId")
}

pub fn central_session(counter: u64) -> CentralSessionId {
    uuid_v7(counter).parse().expect("valid CentralSessionId")
}

pub fn request_nonce(counter: u64) -> RequestId {
    uuid_v7(counter).parse().expect("valid RequestId")
}

pub fn turn_id(counter: u64) -> ApprovalTurnId {
    ApprovalTurnId::parse(&uuid_v7(counter)).expect("valid ApprovalTurnId")
}

pub fn sample_offer(title: &str) -> ProviderAskOffer {
    let options = OfferedOptions::new(vec![
        OfferedOption {
            id: OfferedOptionId::new(1).expect("ordinal 1"),
            label: Label::new("Allow once").expect("label"),
            effect: OptionEffect::Allow,
            lasts: OptionLifetime::ThisRequest {},
        },
        OfferedOption {
            id: OfferedOptionId::new(2).expect("ordinal 2"),
            label: Label::new("Reject once").expect("label"),
            effect: OptionEffect::Decline,
            lasts: OptionLifetime::ThisRequest {},
        },
    ])
    .expect("options");
    ProviderAskOffer::ProviderApproval {
        offer: ApprovalOffer {
            title: Title::new(title).expect("title"),
            description: None,
            subject: None,
            options,
        },
    }
}

pub fn sample_receipt(raise: &Raise) -> RaiseReceipt {
    let raised_at: CentralTime = "2026-12-03T12:00:00Z".parse().expect("utc time");
    RaiseReceipt {
        request_id: raise.request_id().clone(),
        window: ApprovalWindow::from_first_save(raised_at).expect("window"),
    }
}

pub fn sample_decision_ending(raise: &Raise, option_ordinal: u8) -> DeliverEndingRequest {
    let person_id = uuid_v7(9_001).parse().expect("person id");
    DeliverEndingRequest::from_raise(
        raise,
        Ending::Decided {
            answer: ProviderAnswer::Approval {
                option_id: OfferedOptionId::new(option_ordinal).expect("ordinal"),
            },
            by: DecidedBy::Person { person_id },
        },
    )
    .expect("valid ending")
}

pub struct SequentialIdMint {
    next: AtomicU64,
}

impl SequentialIdMint {
    pub fn starting_at(start: u64) -> Self {
        Self {
            next: AtomicU64::new(start),
        }
    }
}

impl ApprovalIdMint for SequentialIdMint {
    fn mint_request_id(&self) -> ApprovalRequestId {
        let value = self.next.fetch_add(1, Ordering::Relaxed);
        uuid_v7(value).parse().expect("valid ApprovalRequestId")
    }
}

#[derive(Clone, Default)]
pub struct ScriptedSessionRecord {
    records: Arc<Mutex<HashMap<String, Option<CentralSessionId>>>>,
    lookups: Arc<AtomicUsize>,
}

impl ScriptedSessionRecord {
    pub fn set(&self, association: &str, central: Option<CentralSessionId>) {
        self.records
            .lock()
            .expect("lock")
            .insert(association.to_owned(), central);
    }

    pub fn lookup_count(&self) -> usize {
        self.lookups.load(Ordering::SeqCst)
    }
}

impl ApprovalSessionRecordPort for ScriptedSessionRecord {
    type ManagedAssociation = String;

    fn central_session_id(&self, association: &String) -> Option<CentralSessionId> {
        self.lookups.fetch_add(1, Ordering::SeqCst);
        self.records
            .lock()
            .expect("lock")
            .get(association)
            .cloned()
            .flatten()
    }
}

#[derive(Clone, Debug)]
pub struct RecordedRaise {
    pub waiting_request: WaitingRequestId,
    pub authority: RunAuthority<String>,
    pub call: CallKey<u64>,
    pub request: Raise,
}

#[derive(Clone, Debug)]
pub struct RecordedStop {
    pub waiting_request: WaitingRequestId,
    pub authority: RunAuthority<String>,
    pub call: CallKey<u64>,
    pub request: StopRequest,
}

pub type RecordedRegistration = (CallKey<u64>, RegisterRunRequest);

#[derive(Clone, Default)]
pub struct ScriptedLink {
    pub now: Arc<Mutex<router_clock::ClockInstant>>,
    pub raises: Arc<Mutex<Vec<RecordedRaise>>>,
    pub stops: Arc<Mutex<Vec<RecordedStop>>>,
    pub retired_links: Arc<Mutex<Vec<LinkAttempt<u64>>>>,
    pub registrations: Arc<Mutex<Vec<RecordedRegistration>>>,
    pub next_raise_dispatch: Arc<Mutex<Option<LinkDispatch>>>,
    pub next_stop_dispatch: Arc<Mutex<Option<LinkDispatch>>>,
}

impl ScriptedLink {
    pub fn raises(&self) -> Vec<RecordedRaise> {
        self.raises.lock().expect("lock").clone()
    }

    pub fn stops(&self) -> Vec<RecordedStop> {
        self.stops.lock().expect("lock").clone()
    }

    pub fn retired_links(&self) -> Vec<LinkAttempt<u64>> {
        self.retired_links.lock().expect("lock").clone()
    }
}

impl ApprovalLinkPort for ScriptedLink {
    fn retry_now(&self) -> router_clock::ClockInstant {
        *self.now.lock().expect("lock")
    }
    type Enrollment = String;
    type Connection = u64;

    fn register_run(
        &self,
        _authority: RunAuthority<Self::Enrollment>,
        call: CallKey<Self::Connection>,
        request: RegisterRunRequest,
    ) {
        self.registrations
            .lock()
            .expect("lock")
            .push((call, request));
    }

    fn send_raise(
        &self,
        waiting_request: WaitingRequestId,
        authority: RunAuthority<Self::Enrollment>,
        call: CallKey<Self::Connection>,
        request: Raise,
    ) -> LinkDispatch {
        self.raises.lock().expect("lock").push(RecordedRaise {
            waiting_request,
            authority,
            call,
            request,
        });
        self.next_raise_dispatch
            .lock()
            .expect("lock")
            .take()
            .unwrap_or(LinkDispatch::InFlight)
    }

    fn send_stop(
        &self,
        waiting_request: WaitingRequestId,
        authority: RunAuthority<Self::Enrollment>,
        call: CallKey<Self::Connection>,
        request: StopRequest,
    ) -> LinkDispatch {
        self.stops.lock().expect("lock").push(RecordedStop {
            waiting_request,
            authority,
            call,
            request,
        });
        self.next_stop_dispatch
            .lock()
            .expect("lock")
            .take()
            .unwrap_or(LinkDispatch::InFlight)
    }

    fn retire_connection(&self, link: LinkAttempt<Self::Connection>) {
        self.retired_links.lock().expect("lock").push(link);
    }
}

#[derive(Debug, Eq, PartialEq)]
pub struct RecordedSubmission {
    pub waiting_request: WaitingRequestId,
    pub reply: ReplyKind,
}

#[derive(Clone)]
pub struct ScriptedHarness {
    values: Arc<HarnessApprovalValues>,
    pub submissions: Arc<Mutex<Vec<RecordedSubmission>>>,
    pub revocations: Arc<Mutex<Vec<WaitingRequestId>>>,
    pub releases: Arc<Mutex<Vec<WaitingRequestId>>>,
    pub next_submission_kind: Arc<Mutex<ReplySubmissionKind>>,
}

impl ScriptedHarness {
    pub fn new(values: Arc<HarnessApprovalValues>) -> Self {
        Self {
            values,
            submissions: Arc::new(Mutex::new(Vec::new())),
            revocations: Arc::new(Mutex::new(Vec::new())),
            releases: Arc::new(Mutex::new(Vec::new())),
            next_submission_kind: Arc::new(Mutex::new(ReplySubmissionKind::Handover(
                ReplyHandoverKind::HandedToConnection,
            ))),
        }
    }

    pub fn submission_count(&self) -> usize {
        self.submissions.lock().expect("lock").len()
    }

    pub fn take_submissions(&self) -> Vec<RecordedSubmission> {
        std::mem::take(&mut *self.submissions.lock().expect("lock"))
    }
}

impl ApprovalHarnessPort for ScriptedHarness {
    fn submit_started_reply(&self, submission: StartedReplySubmission) -> ReplySubmissionOutcome {
        let (waiting_request, reply) = submission.into_parts();
        self.submissions
            .lock()
            .expect("lock")
            .push(RecordedSubmission {
                waiting_request,
                reply: reply.into_kind(),
            });
        let kind = *self.next_submission_kind.lock().expect("lock");
        self.values.reply_submission_outcome(kind)
    }

    fn revoke_wait_binding(&self, revocation: WaitBindingRevocation) {
        self.revocations
            .lock()
            .expect("lock")
            .push(revocation.waiting_request().clone());
    }

    fn release_unstarted_wait(&self, release: UnstartedWaitRelease) -> WaitReleaseOutcome {
        self.releases
            .lock()
            .expect("lock")
            .push(release.waiting_request().clone());
        self.values
            .wait_release_outcome(WaitReleaseKind::ReleasedWithoutReply)
    }
}

#[derive(Default)]
pub struct RecordingObserver {
    pub conflicts: Mutex<Vec<RecordedEndingConflict>>,
    pub writer_outcomes: Mutex<Vec<(WaitingRequestId, WriterOutcome)>>,
    pub unstarted_releases: Mutex<Vec<(WaitingRequestId, WaitReleaseKind)>>,
}

impl CustodyObserver for RecordingObserver {
    fn on_ending_conflict(&self, conflict: RecordedEndingConflict) {
        self.conflicts.lock().expect("lock").push(conflict);
    }

    fn on_writer_resolved(&self, waiting_request: &WaitingRequestId, outcome: WriterOutcome) {
        self.writer_outcomes
            .lock()
            .expect("lock")
            .push((waiting_request.clone(), outcome));
    }

    fn on_unstarted_release(&self, waiting_request: &WaitingRequestId, kind: WaitReleaseKind) {
        self.unstarted_releases
            .lock()
            .expect("lock")
            .push((waiting_request.clone(), kind));
    }
}

pub type TestService =
    ApprovalCustodyService<ScriptedHarness, ScriptedLink, ScriptedSessionRecord, SequentialIdMint>;

/// The session log as custody sees it: records each open-force and, unless held, answers it
/// `Forced` at once through the attached custody callbacks.
#[derive(Clone, Default)]
pub struct ForcingWaitLog {
    callbacks: Arc<std::sync::OnceLock<std::sync::Weak<dyn ApprovalWaitForceCallbacks>>>,
    pub opened: Arc<Mutex<Vec<(WaitingRequestId, String)>>>,
    pub opened_links: Arc<Mutex<Vec<WaitLogLink>>>,
    pub closed: Arc<Mutex<Vec<WaitLogClose>>>,
    held: Arc<std::sync::atomic::AtomicBool>,
    /// While set, the log fails to save every close, as a busy file would.
    closes_unsaved: Arc<std::sync::atomic::AtomicBool>,
}

impl ForcingWaitLog {
    pub fn attach(&self, callbacks: &Arc<dyn ApprovalWaitForceCallbacks>) {
        let _attached = self.callbacks.set(Arc::downgrade(callbacks));
    }

    /// Holds every later open-force unanswered until the test answers it.
    pub fn hold(&self) {
        self.held.store(true, Ordering::Release);
    }

    /// While `unsaved`, every close fails to save and is reported back to custody.
    pub fn set_closes_unsaved(&self, unsaved: bool) {
        self.closes_unsaved.store(unsaved, Ordering::Release);
    }

    pub fn answer(&self, waiting_request: &WaitingRequestId, outcome: WaitForceOutcome) {
        if let Some(callbacks) = self.callbacks.get().and_then(std::sync::Weak::upgrade) {
            callbacks.on_wait_forced(waiting_request, outcome);
        }
    }
}

impl<Association: Send + 'static> ApprovalWaitLogPort<Association> for ForcingWaitLog {
    fn force_wait_open(&self, open: WaitLogOpen<Association>) {
        let private_ref = open.private_ref.to_string();
        self.opened
            .lock()
            .expect("lock")
            .push((open.waiting_request.clone(), private_ref.clone()));
        self.opened_links
            .lock()
            .expect("lock")
            .push(open.link.clone());
        if !self.held.load(Ordering::Acquire) {
            self.answer(
                &open.waiting_request,
                WaitForceOutcome::Forced {
                    durable_ref: format!("event-for-{private_ref}"),
                },
            );
        }
    }

    fn record_wait_closed(&self, close: WaitLogClose) {
        if self.closes_unsaved.load(Ordering::Acquire) {
            if let Some(callbacks) = self.callbacks.get().and_then(std::sync::Weak::upgrade) {
                callbacks.on_wait_close_not_saved(close);
            }
            return;
        }
        self.closed.lock().expect("lock").push(close);
    }
}

pub struct TestRig {
    pub service: Arc<TestService>,
    pub wait_log: ForcingWaitLog,
    pub harness: ScriptedHarness,
    pub link: ScriptedLink,
    pub sessions: ScriptedSessionRecord,
    pub observer: Arc<RecordingObserver>,
    pub harness_values: Arc<HarnessApprovalValues>,
    pub owner_values: SessionOwnerApprovalValues,
    pub authority: RunAuthority<String>,
    pub binding: LocalSessionBindingId,
    next_nonce: AtomicU64,
    next_dial: AtomicU64,
}

impl TestRig {
    pub fn new(run_seed: u64) -> Self {
        let (harness_values, custody_values, owner_values) = approval_value_builders();
        let harness_values = Arc::new(harness_values);
        let harness = ScriptedHarness::new(Arc::clone(&harness_values));
        let link = ScriptedLink::default();
        let sessions = ScriptedSessionRecord::default();
        let observer = Arc::new(RecordingObserver::default());
        let authority = RunAuthority {
            enrollment: "enr-1".to_owned(),
            router_run: router_run(run_seed),
        };
        let wait_log = ForcingWaitLog::default();
        let service = Arc::new(ApprovalCustodyService::with_observer(
            authority.clone(),
            custody_values,
            harness.clone(),
            link.clone(),
            sessions.clone(),
            SequentialIdMint::starting_at(run_seed * 10_000 + 1),
            Arc::clone(&observer) as Arc<dyn CustodyObserver>,
            Arc::new(wait_log.clone()),
        ));
        wait_log.attach(&(Arc::clone(&service) as Arc<dyn ApprovalWaitForceCallbacks>));
        let binding = owner_values.allocate_session_binding(request_nonce(1));
        sessions.set("session-alpha", Some(central_session(500)));
        service.register_session_binding(binding.clone(), "session-alpha".to_owned());
        Self {
            service,
            wait_log,
            harness,
            link,
            sessions,
            observer,
            harness_values,
            owner_values,
            authority,
            binding,
            next_nonce: AtomicU64::new(100),
            next_dial: AtomicU64::new(1),
        }
    }

    pub fn make_ready(&self, connection: u64) -> LinkAttempt<u64> {
        let dial = self.next_dial.fetch_add(1, Ordering::Relaxed);
        let link = LinkAttempt {
            connection,
            dial: DialAttempt::new(dial),
        };
        let call = CallKey {
            link: link.clone(),
            attempt: CallAttempt::new(dial),
        };
        assert!(
            self.service
                .on_run_gate_event(RunGateEvent::DialStarted { link: link.clone() })
        );
        assert!(self.service.on_run_gate_event(RunGateEvent::Welcome {
            authority: self.authority.clone(),
            link: link.clone(),
        }));
        assert!(
            self.service
                .on_run_gate_event(RunGateEvent::PublishRegistration { call: call.clone() })
        );
        assert!(
            self.service
                .on_run_gate_event(RunGateEvent::RegistrationReply {
                    call,
                    reply: RegisterRunReply::Registered {},
                })
        );
        link
    }

    pub fn make_ask(
        &self,
        binding: LocalSessionBindingId,
        title: &str,
    ) -> (WaitingRequestId, ApprovalAsk) {
        let nonce = self.next_nonce.fetch_add(1, Ordering::Relaxed);
        let scope = ApprovalScope::from_admitted_turn(
            binding,
            NonZeroU64::new(1).expect("run 1"),
            turn_id(nonce),
        );
        let ask = self.harness_values.admitted_ask(
            scope,
            request_nonce(nonce + 50_000),
            sample_offer(title),
        );
        let wait_id = ask.waiting_request().clone();
        (wait_id, ask)
    }

    /// An ask about the agent's tool call `tool_call`, as the harness admits a permission.
    pub fn make_tool_ask(
        &self,
        binding: LocalSessionBindingId,
        title: &str,
        tool_call: &str,
    ) -> (WaitingRequestId, ApprovalAsk) {
        let nonce = self.next_nonce.fetch_add(1, Ordering::Relaxed);
        let scope = ApprovalScope::from_admitted_turn(
            binding,
            NonZeroU64::new(1).expect("run 1"),
            turn_id(nonce),
        );
        let ask = self.harness_values.admitted_tool_ask(
            scope,
            request_nonce(nonce + 50_000),
            sample_offer(title),
            switchboard_approval_ports::ApprovalToolCallId::from_agent(tool_call)
                .expect("a named tool call"),
        );
        let wait_id = ask.waiting_request().clone();
        (wait_id, ask)
    }
}
