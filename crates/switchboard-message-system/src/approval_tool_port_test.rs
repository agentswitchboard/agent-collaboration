#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! `ApprovalCoordinator` over a scripted work link and proof owner: a caller with no local
//! proof sends nothing; a caller with one presents exactly its own session and secret; every
//! Central reply returns whole; a lost write names the operation id it left with while a lost
//! read does not; and Central's proof refusal stays distinct from a link outage. No wall clock:
//! the deadline comes from an injected manual clock.

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};

use router_clock::ManualClock;
use serde_json::{Value, json};
use switchboard_coordination_ports::approval_tools::{
    AdmittedLocalSession, ApprovalDecideCall, ApprovalOperationId, ApprovalPassOnCall,
    ProviderAnswer, SessionRef,
};
use switchboard_coordination_ports::wake_tools::WakeOperationFuture;

use super::*;

const REQUEST: &str = "019f0000-0000-7000-8000-000000000001";
const OPERATION: &str = "019f0000-0000-7000-8000-000000000002";
const CENTRAL_SESSION: &str = "019f0000-0000-7000-8000-000000000004";
const ORGANIZATION: &str = "019f0000-0000-7000-8000-000000000006";
const MACHINE: &str = "019f0000-0000-7000-8000-000000000007";
const PERSON: &str = "019f0000-0000-7000-8000-000000000008";
const SECRET_BYTES: [u8; 32] = [7; 32];

#[derive(Clone, Copy)]
enum Script {
    Answer,
    Visible,
    EndedOnly,
    Lose,
    RejectProof,
    LinkDown,
    LaneFull,
}

struct ScriptedLink {
    script: Script,
    calls: AtomicUsize,
    presented: Mutex<Vec<(String, String, Value)>>,
}

impl ScriptedLink {
    fn new(script: Script) -> Arc<Self> {
        Arc::new(Self {
            script,
            calls: AtomicUsize::new(0),
            presented: Mutex::new(Vec::new()),
        })
    }

    fn record<Input: serde::Serialize>(
        &self,
        target: &ApprovalServiceTarget,
        call: &ApprovalSessionCall<SessionSecret, Input>,
    ) {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.presented.lock().unwrap().push((
            serde_json::to_value(&target.organization_id)
                .unwrap()
                .as_str()
                .unwrap()
                .to_owned(),
            call.session_id.to_string(),
            json!({
                "secretMatches": call.secret == SessionSecret::from_bytes(&SECRET_BYTES),
                "input": serde_json::to_value(&call.input).unwrap(),
            }),
        ));
    }

    fn outcome<Reply>(&self, reply: Reply) -> CentralWorkOutcome<Reply> {
        match self.script {
            Script::Answer | Script::Visible | Script::EndedOnly => {
                CentralWorkOutcome::Answered(reply)
            }
            Script::Lose => CentralWorkOutcome::AnswerLost(CallEnding::Deadline),
            Script::RejectProof => {
                CentralWorkOutcome::RefusedByCentral(LinkCallRefusal::SessionProofNotAccepted)
            }
            Script::LinkDown => {
                CentralWorkOutcome::NotReached(CallNotReached::Ended(CallEnding::TransportLost))
            }
            Script::LaneFull => CentralWorkOutcome::NotReached(CallNotReached::LaneFull),
        }
    }
}

impl ApprovalWorkLink for Arc<ScriptedLink> {
    fn is_connected(&self) -> bool {
        true
    }

    fn list(
        &self,
        target: ApprovalServiceTarget,
        call: ApprovalSessionCall<SessionSecret, ListApprovalsForSessionRequest>,
        _deadline: ClockInstant,
    ) -> WorkCall<'_, ListApprovalsForSessionReply> {
        self.record(&target, &call);
        let items = if matches!(self.script, Script::Visible | Script::EndedOnly) {
            use switchboard_coordination_ports::approval_tools::{
                ApprovalSummaryEnding, ApprovalSummaryState, RequestSummary,
            };
            let waiting = RequestSummary::from(&visible_request());
            let ended = RequestSummary {
                request_id: ENDED.parse().unwrap(),
                state: ApprovalSummaryState::Ended {
                    ending: ApprovalSummaryEnding::Decided,
                },
                ..waiting.clone()
            };
            if matches!(self.script, Script::EndedOnly) {
                vec![ended]
            } else {
                vec![ended, waiting]
            }
        } else {
            Vec::new()
        };
        let reply = ListApprovalsForSessionReply::Page { items, next: None };
        Box::pin(std::future::ready(self.outcome(reply)))
    }

    fn read(
        &self,
        target: ApprovalServiceTarget,
        call: ApprovalSessionCall<SessionSecret, ReadApprovalForSessionRequest>,
        _deadline: ClockInstant,
    ) -> WorkCall<'_, ReadApprovalForSessionReply> {
        self.record(&target, &call);
        let reply = if matches!(self.script, Script::Visible) {
            ReadApprovalForSessionReply::Request {
                view: Box::new(visible_request()),
            }
        } else {
            ReadApprovalForSessionReply::NotVisible {}
        };
        Box::pin(std::future::ready(self.outcome(reply)))
    }

    fn decide(
        &self,
        target: ApprovalServiceTarget,
        call: ApprovalSessionCall<SessionSecret, DecideApprovalAsSessionRequest>,
        _deadline: ClockInstant,
    ) -> WorkCall<'_, DecideApprovalAsSessionReply> {
        self.record(&target, &call);
        let reply = serde_json::from_value(json!({
            "kind": "alreadyDecided",
            "by": {"kind": "person", "personId": PERSON},
            "at": "2026-12-05T10:00:00Z"
        }))
        .unwrap();
        Box::pin(std::future::ready(self.outcome(reply)))
    }

    fn pass_on(
        &self,
        target: ApprovalServiceTarget,
        call: ApprovalSessionCall<SessionSecret, PassOnApprovalRequest>,
        _deadline: ClockInstant,
    ) -> WorkCall<'_, PassOnApprovalReply> {
        self.record(&target, &call);
        let reply = serde_json::from_value(
            json!({"kind": "passedOn", "to": {"kind": "session", "sessionId": CENTRAL_SESSION}}),
        )
        .unwrap();
        Box::pin(std::future::ready(self.outcome(reply)))
    }
}

/// The proof owner: holds the caller's proof or none, and counts lookups.
struct ProofOwner {
    holds_proof: bool,
    lookups: AtomicUsize,
}

impl LocalSessionProofProvider for ProofOwner {
    fn proof_for<'call>(
        &'call self,
        _caller: &'call AdmittedLocalSession,
    ) -> WakeOperationFuture<'call, Option<LocalSessionCentralProof>> {
        self.lookups.fetch_add(1, Ordering::SeqCst);
        let proof = self.holds_proof.then(|| LocalSessionCentralProof {
            organization_id: serde_json::from_value(json!(ORGANIZATION)).unwrap(),
            central_session_id: CENTRAL_SESSION.parse().unwrap(),
            secret: SessionSecret::from_bytes(&SECRET_BYTES),
        });
        Box::pin(async move { Ok(proof) })
    }
}

fn coordinator(script: Script, holds_proof: bool) -> (ApprovalCoordinator, Arc<ScriptedLink>) {
    let link = ScriptedLink::new(script);
    let clock = Arc::new(ManualClock::new("2026-12-05T10:00:00Z".parse().unwrap()));
    let coordinator = ApprovalCoordinator::with_link(
        Box::new(link.clone()),
        Arc::new(ProofOwner {
            holds_proof,
            lookups: AtomicUsize::new(0),
        }),
        clock,
    );
    (coordinator, link)
}

fn caller() -> AdmittedLocalSession {
    AdmittedLocalSession::admitted_by_local_session_directory(SessionRef {
        machine_id: MACHINE.parse().unwrap(),
        session_id: "provider/parent".parse().unwrap(),
    })
}

fn decide_call() -> ApprovalDecideCall {
    ApprovalDecideCall {
        request_id: REQUEST.parse().unwrap(),
        operation_id: OPERATION.parse().unwrap(),
        answer: serde_json::from_value::<ProviderAnswer>(
            json!({"kind": "approval", "optionId": 1}),
        )
        .unwrap(),
    }
}

fn pass_on_call() -> ApprovalPassOnCall {
    ApprovalPassOnCall {
        request_id: REQUEST.parse().unwrap(),
        operation_id: OPERATION.parse().unwrap(),
    }
}

#[tokio::test]
async fn a_caller_without_a_local_proof_sends_nothing_to_central() {
    // Arrange
    let (coordinator, link) = coordinator(Script::Answer, false);
    let caller = caller();

    // Act
    let results = [
        coordinator.list(&caller, None).await.map(|_| ()),
        coordinator
            .read(&caller, REQUEST.parse().unwrap())
            .await
            .map(|_| ()),
        coordinator.decide(&caller, decide_call()).await.map(|_| ()),
        coordinator
            .pass_on(&caller, pass_on_call())
            .await
            .map(|_| ()),
    ];

    // Assert
    for result in results {
        assert_eq!(result, Err(ApprovalToolRefusal::SessionNotAdmitted));
    }
    assert_eq!(link.calls.load(Ordering::SeqCst), 0, "central_calls == 0");
}

#[tokio::test]
async fn a_caller_with_a_proof_presents_its_own_session_and_gets_centrals_reply_whole() {
    // Arrange
    let (coordinator, link) = coordinator(Script::Answer, true);
    let caller = caller();

    // Act
    let decided = coordinator.decide(&caller, decide_call()).await.unwrap();
    let passed = coordinator.pass_on(&caller, pass_on_call()).await.unwrap();
    let page = coordinator.list(&caller, None).await.unwrap();

    // Assert: Central's typed fields arrive untouched.
    assert_eq!(
        serde_json::to_value(&decided).unwrap(),
        json!({
            "kind": "alreadyDecided",
            "by": {"kind": "person", "personId": PERSON},
            "at": "2026-12-05T10:00:00Z"
        })
    );
    assert_eq!(
        serde_json::to_value(&passed).unwrap(),
        json!({"kind": "passedOn", "to": {"kind": "session", "sessionId": CENTRAL_SESSION}})
    );
    assert_eq!(
        serde_json::to_value(&page).unwrap(),
        json!({"kind": "page", "items": [], "next": null})
    );
    let presented = link.presented.lock().unwrap();
    assert_eq!(presented.len(), 3);
    for (organization, session, detail) in presented.iter() {
        assert_eq!(organization, ORGANIZATION);
        assert_eq!(session, CENTRAL_SESSION);
        assert_eq!(detail["secretMatches"], json!(true));
    }
    assert_eq!(
        presented[0].2["input"],
        json!({
            "requestId": REQUEST, "operationId": OPERATION,
            "value": {"kind": "approval", "optionId": 1}
        })
    );
    assert_eq!(presented[2].2["input"], json!({"cursor": null}));
}

#[tokio::test]
async fn a_lost_write_names_its_operation_id_and_a_lost_read_does_not() {
    // Arrange
    let (coordinator, _link) = coordinator(Script::Lose, true);
    let caller = caller();
    let lost_write = ApprovalToolRefusal::AnswerLost(ApprovalLostAnswer::Write {
        operation_id: OPERATION.parse::<ApprovalOperationId>().unwrap(),
    });

    // Act / Assert
    assert_eq!(
        coordinator.decide(&caller, decide_call()).await,
        Err(lost_write.clone())
    );
    assert_eq!(
        coordinator.pass_on(&caller, pass_on_call()).await,
        Err(lost_write)
    );
    assert_eq!(
        coordinator.list(&caller, None).await,
        Err(ApprovalToolRefusal::AnswerLost(ApprovalLostAnswer::Read {}))
    );
}

#[tokio::test]
async fn centrals_proof_refusal_is_its_own_stage_not_a_link_outage() {
    let (rejected, _) = coordinator(Script::RejectProof, true);
    let (down, _) = coordinator(Script::LinkDown, true);
    let (busy, _) = coordinator(Script::LaneFull, true);
    let caller = caller();

    assert_eq!(
        rejected.read(&caller, REQUEST.parse().unwrap()).await,
        Err(ApprovalToolRefusal::SessionProofNotAccepted)
    );
    assert_eq!(
        down.read(&caller, REQUEST.parse().unwrap()).await,
        Err(ApprovalToolRefusal::TransportUnavailable)
    );
    assert_eq!(
        busy.read(&caller, REQUEST.parse().unwrap()).await,
        Err(ApprovalToolRefusal::CentralBusy)
    );
}

#[test]
fn every_ending_after_dispatch_keeps_the_write_recoverable() {
    let lost = ApprovalLostAnswer::Write {
        operation_id: OPERATION.parse().unwrap(),
    };
    // A reply that did not match its call is no proof the write had no effect.
    for ending in [
        CallEnding::InvalidFrame,
        CallEnding::Deadline,
        CallEnding::WriterWindowElapsed,
        CallEnding::TransportLost,
        CallEnding::DeliveryConsumerStalled,
        CallEnding::SettingsChanged,
        CallEnding::Shutdown,
        CallEnding::DriverDropped,
        CallEnding::CallerCancelled,
    ] {
        assert_eq!(
            approval_reply::<()>(CentralWorkOutcome::AnswerLost(ending), lost.clone()),
            Err(ApprovalToolRefusal::AnswerLost(lost.clone()))
        );
    }
    // Only a request that never left this Mac is an unexpected-reply refusal with no id.
    assert_eq!(
        approval_reply::<()>(
            CentralWorkOutcome::NotReached(CallNotReached::InvalidFrame),
            lost
        ),
        Err(ApprovalToolRefusal::UnexpectedReply)
    );
}

#[test]
fn a_proof_debug_print_never_shows_the_secret() {
    let proof = LocalSessionCentralProof {
        organization_id: serde_json::from_value(json!(ORGANIZATION)).unwrap(),
        central_session_id: CENTRAL_SESSION.parse().unwrap(),
        secret: SessionSecret::from_bytes(&SECRET_BYTES),
    };
    let call = ApprovalSessionCall {
        session_id: proof.central_session_id.clone(),
        secret: SessionSecret::from_bytes(&SECRET_BYTES),
        input: ListApprovalsForSessionRequest { cursor: None },
    };
    let printed = format!("{proof:?} {call:?}");
    let secret = serde_json::to_value(SessionSecret::from_bytes(&SECRET_BYTES)).unwrap();
    assert!(!printed.contains(secret.as_str().unwrap()), "{printed}");
}

const ENDED: &str = "019f0000-0000-7000-8000-000000000009";

fn visible_request() -> switchboard_coordination_ports::approval_tools::RequestView {
    serde_json::from_value(json!({
        "kind":"providerApproval", "requestId":REQUEST, "sessionId":CENTRAL_SESSION,
        "offer":{"title":"Read the plan","description":null,"subject":null,
            "options":[{"id":1,"label":"Once","effect":"allow","lasts":{"kind":"thisRequest"}}]},
        "state":{"kind":"waiting","status":"pending"},
        "window":{"raisedAt":"2026-12-05T10:00:00Z","deadline":"2026-12-05T11:00:00Z"}
    }))
    .unwrap()
}

#[tokio::test]
async fn rex_observations_follow_successful_caller_scoped_approval_answers() {
    #[derive(Default)]
    struct Observations(Mutex<Vec<Vec<ApprovalRequestId>>>);
    impl switchboard_message_custody::fallback_nudge::FallbackNudgePort for Observations {
        fn enqueue_waiting(
            &self,
            _: switchboard_message_custody::fallback_nudge::WaitingFallbackBatch,
        ) {
        }
        fn notify_inbox_read(
            &self,
            _: &SessionRef,
            _: &[switchboard_message_custody::handover_notice::MessageId],
        ) {
        }
        fn notify_approvals_observed(&self, target: &SessionRef, ids: &[ApprovalRequestId]) {
            assert_eq!(target, caller().address());
            self.0.lock().unwrap().push(ids.to_vec());
        }
    }
    let observations = Arc::new(Observations::default());
    let port = coordinator(Script::Answer, true)
        .0
        .with_fallback_nudge(Some(observations.clone()));
    let caller = caller();
    let visible = coordinator(Script::Visible, true)
        .0
        .with_fallback_nudge(Some(observations.clone()));
    let request: ApprovalRequestId = REQUEST.parse().unwrap();
    let cursor = Some(ENDED.parse().unwrap());
    visible.read(&caller, request.clone()).await.unwrap();
    assert_eq!(*observations.0.lock().unwrap(), [vec![request.clone()]]);
    visible.list(&caller, None).await.unwrap();
    visible.list(&caller, cursor.clone()).await.unwrap();
    let ended_only = coordinator(Script::EndedOnly, true)
        .0
        .with_fallback_nudge(Some(observations.clone()));
    ended_only.list(&caller, None).await.unwrap();
    let page = vec![ENDED.parse().unwrap(), request.clone()];
    let expected = vec![
        vec![request],
        page.clone(),
        page,
        vec![ENDED.parse().unwrap()],
    ];
    assert_eq!(*observations.0.lock().unwrap(), expected);
    port.read(&caller, ENDED.parse().unwrap()).await.unwrap();
    port.list(&caller, cursor).await.unwrap();
    assert_eq!(
        *observations.0.lock().unwrap(),
        expected,
        "an empty continuation cannot clear pending approvals"
    );
    observations.0.lock().unwrap().clear();
    port.list(&caller, None).await.unwrap();
    port.decide(&caller, decide_call()).await.unwrap();
    port.pass_on(&caller, pass_on_call()).await.unwrap();
    let lost = coordinator(Script::Lose, true)
        .0
        .with_fallback_nudge(Some(observations.clone()));
    assert!(lost.list(&caller, None).await.is_err());
    assert_eq!(
        *observations.0.lock().unwrap(),
        [
            vec![],
            vec![decide_call().request_id],
            vec![pass_on_call().request_id]
        ]
    );
}
