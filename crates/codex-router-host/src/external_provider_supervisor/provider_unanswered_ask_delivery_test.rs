#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! T-0185 on the wire of the real owner: an agent that behaves as `agy acp`
//! does, whose script takes each frame only in the stated order. Custody is
//! scripted, so a case ends an ask exactly when it means to.

use std::{path::Path, sync::Arc};

use acp_client_runtime::{
    ProviderBehavior,
    approval_bridge::{AcpApprovalCustodyAttachment, AcpApprovalHarness},
    approval_bridge_support::ScriptedCustody,
};
use approval_request_protocol::{
    DecidedBy, HolderEnding, OfferedOptionId, ProviderCancellation, QuestionAnswer,
};
use collaboration_contracts::ProviderConversationBackend as _;
use collaboration_protocol::{
    ConversationBindingIdentity, ConversationCancelRequest, ConversationPromptRequest,
    MessageContent, MessageDelivery, MessageText, OperationId, ProviderOperationKind,
    ProviderRequestedPolicy, ProviderWorkingDirectory, RouterAccess, SessionId, SessionRef,
};
use provider_session_machines::{
    session_lifecycle_machine::RestoreVia, session_owner::SessionSnapshot,
    session_turn_machine::SessionTurn,
};
use serde_json::{Value, json};
use switchboard_approval_ports::{
    ApprovalCustodyPort, ApprovalHarnessPort as _, CustodyApprovalValues, LocalApprovalRefusal,
    LocalSessionBindingId, MacWaitCause, ProviderAskEnding, ReplyKind, ReplyableStopCause,
    SessionBindingCustodyPort, WaitingRequestId, approval_value_builders,
};
use switchboard_session_store::ProviderOperationStore;
use switchboard_session_store_contracts::{ProviderOperationAdmission, ProviderSessionRecord};
use tokio::sync::Mutex;

use crate::{ExternalProviderSupervisor, provider_test_support::AcpFixtureScript};

const SESSION: &str = "unanswered-session";
const WORK: &str = "do the work";
/// Runtime turns in which a message sent too early would reach the agent.
const TURNS_FOR_AN_EARLY_MESSAGE: u32 = 512;

/// agy 1.6.4's refusal of a prompt while one of its asks is open.
const AGY_ASK_OPEN: &str = "Can't add this prompt to session unanswered-session: the running \
     prompt is waiting for a permission or question answer; answer it or send session/cancel, \
     then send this prompt again";

struct NoBindingRecord;
impl SessionBindingCustodyPort for NoBindingRecord {
    type ManagedAssociation = SessionRef;
    fn register_session_binding(&self, _: LocalSessionBindingId, _: SessionRef) {}
    fn retire_session_binding(&self, _: LocalSessionBindingId) {}
}

struct AskingAgent {
    root: tempfile::TempDir,
    supervisor: Arc<ExternalProviderSupervisor>,
    target: SessionRef,
    /// The prompt operation the agent works on.
    work: OperationId,
    custody: Arc<ScriptedCustody>,
    harness: Arc<AcpApprovalHarness>,
    custody_values: CustodyApprovalValues,
    snapshots: tokio::sync::watch::Receiver<SessionSnapshot>,
}

/// The agent's script up to the prompt that starts its work.
fn working_agent() -> AcpFixtureScript {
    AcpFixtureScript::new()
        .expect_request("init", "initialize", json!({"protocolVersion": 1}))
        .respond(
            "init",
            json!({
                "protocolVersion": 1,
                "agentCapabilities": {"loadSession": true, "mcpCapabilities": {"http": true}},
                "agentInfo": {"name": "asking-agent", "version": "1"}
            }),
        )
        .expect_request("load", "session/load", json!({"sessionId": SESSION}))
        .respond("load", json!({}))
        .expect_request("work", "session/prompt", prompt(WORK))
}

fn prompt(text: &str) -> Value {
    json!({"sessionId": SESSION, "prompt": [{"type": "text", "text": text}]})
}

fn permission(id: u64, title: &str) -> Value {
    json!({
        "jsonrpc": "2.0", "id": id, "method": "session/request_permission",
        "params": {
            "sessionId": SESSION,
            "toolCall": {"toolCallId": format!("tool-{id}"), "title": title, "kind": "execute"},
            "options": [
                {"optionId": "allow", "name": "Allow", "kind": "allow_once"},
                {"optionId": "deny", "name": "Deny", "kind": "reject_once"}
            ]
        }
    })
}

fn answered(id: u64, outcome: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": {"outcome": outcome}})
}

fn cancelled(id: u64) -> Value {
    answered(id, json!({"outcome": "cancelled"}))
}

fn permission_ending(ending: HolderEnding<OfferedOptionId, ProviderCancellation>) -> ReplyKind {
    ReplyKind::CentralEnding(ProviderAskEnding::ProviderApproval { ending })
}

fn denied() -> ReplyKind {
    permission_ending(HolderEnding::Decided {
        answer: OfferedOptionId::new(2).unwrap(),
        by: DecidedBy::Person {
            person_id: "01900000-0000-7000-8000-000000000099".parse().unwrap(),
        },
    })
}

fn timed_out() -> ReplyKind {
    permission_ending(HolderEnding::TimedOut {})
}

fn correction_of(titled: &str, did_not_run: &str) -> String {
    format!(
        "[Switchboard] Correction to the last tool result: nobody refused it. The {titled} timed \
         out after 1 hour without an answer.{did_not_run} You may ask again if you still need it."
    )
}

impl AskingAgent {
    /// Loads the session under the real owner, with approval custody attached
    /// as the Host attaches it, and starts the agent's work.
    async fn start(
        script: impl FnOnce(&Path) -> AcpFixtureScript,
        behavior: Arc<dyn ProviderBehavior>,
    ) -> Self {
        let root = tempfile::tempdir().unwrap();
        let clock = crate::push_delivery_test_support::manual_clock();
        let identity = crate::external_provider_supervisor::tests::binding();
        let target = SessionRef {
            endpoint: identity.endpoint.clone(),
            session_id: SessionId::try_from(SESSION.to_owned()).unwrap(),
        };
        let mut store = ProviderOperationStore::open(&root.path().join("operations.sqlite"))
            .await
            .unwrap();
        let record = ProviderSessionRecord {
            antigravity_account_id: None,
            target: target.clone(),
            working_directory: ProviderWorkingDirectory::try_from(
                root.path().display().to_string(),
            )
            .unwrap(),
            requested_policy: ProviderRequestedPolicy {
                access: RouterAccess::WriteRestricted,
            },
            created_by: target.clone().into(),
            approver: target.clone().into(),
            updated_at_ms: 0,
            resume: Default::default(),
        };
        let load = OperationId::generate();
        store.record_session(&record).await.unwrap();
        store
            .admit(ProviderOperationAdmission {
                operation_id: load.clone(),
                operation_kind: ProviderOperationKind::ConversationLoad,
                binding: ConversationBindingIdentity::ExternalProvider {
                    binding: identity.clone(),
                },
                admitted_at_ms: 0,
            })
            .await
            .unwrap();
        store.record_target(&load, &target, 0).await.unwrap();
        store.mark_may_have_dispatched(&load, 0).await.unwrap();
        let (supervisor, _hub) = crate::provider_test_support::bind_scripted_provider(
            identity.clone(),
            script(root.path())
                .record_diagnostics(root.path().join("unexpected-frame"))
                .launch(),
            Arc::new(Mutex::new(store)),
            behavior,
            clock.clone(),
        )
        .await
        .unwrap();
        let supervisor = Arc::new(supervisor);
        let (harness_values, custody_values, owner_values) = approval_value_builders();
        let harness_values = Arc::new(harness_values);
        let harness = Arc::new(AcpApprovalHarness::new(Arc::clone(&harness_values)));
        let custody = Arc::new(ScriptedCustody::new());
        supervisor.attach_approval_custody(
            AcpApprovalCustodyAttachment::new(
                Arc::clone(&custody) as Arc<dyn ApprovalCustodyPort + Send + Sync>,
                Arc::clone(&harness),
                harness_values,
                clock,
            ),
            Arc::new(NoBindingRecord),
            Arc::new(owner_values),
        );
        let owner = supervisor.session_owner_for(&target).unwrap();
        owner
            .restore_explicit(
                load.as_str().parse().unwrap(),
                RestoreVia::Load,
                Box::new(record),
            )
            .await
            .unwrap();
        let work = OperationId::generate();
        supervisor
            .prompt(ConversationPromptRequest {
                operation_id: work.clone(),
                target: target.clone(),
                generation: Some(identity.generation),
                requested_by: target.clone().into(),
                approver: target.clone().into(),
                delivery: MessageDelivery::Auto,
                input_id: None,
                prompt: MessageContent::HumanUser {
                    text: MessageText::try_from(WORK.to_owned()).unwrap(),
                },
            })
            .await
            .unwrap();
        Self {
            root,
            supervisor,
            target,
            work,
            custody,
            harness,
            custody_values,
            snapshots: owner.snapshots(),
        }
    }

    fn answer(&self, wait: &WaitingRequestId, reply: ReplyKind) {
        let _handed_over = self.harness.submit_started_reply(
            self.custody_values
                .started_reply_submission(wait.clone(), reply),
        );
    }

    async fn cancel_the_work(&self) {
        self.supervisor
            .cancel(ConversationCancelRequest {
                operation_id: OperationId::generate(),
                target_operation_id: self.work.clone(),
                target: self.target.clone(),
                generation: Some(crate::external_provider_supervisor::tests::binding().generation),
                requested_by: self.target.clone().into(),
                approver: self.target.clone().into(),
            })
            .await
            .unwrap();
    }

    async fn until(&mut self, condition: impl FnMut(&SessionSnapshot) -> bool) {
        let _snapshot = self.snapshots.wait_for(condition).await.unwrap();
    }

    /// Gives a message that should not go out yet the time to go out.
    async fn let_an_early_message_through(&self) {
        for _ in 0..TURNS_FOR_AN_EARLY_MESSAGE {
            tokio::task::yield_now().await;
        }
    }

    /// Stops the agent, whose script must have met no frame it did not expect.
    async fn finish(self) -> tempfile::TempDir {
        self.supervisor.shutdown().await.unwrap();
        let unexpected = std::fs::read_to_string(self.root.path().join("unexpected-frame"));
        assert!(unexpected.is_err(), "unexpected frame: {unexpected:?}");
        self.root
    }
}

fn agy() -> Arc<dyn ProviderBehavior> {
    Arc::new(acp_provider_adapters::AntigravityAcpBehavior)
}

fn is_idle(snapshot: &SessionSnapshot) -> bool {
    snapshot.turn == SessionTurn::Idle && snapshot.last_live_turn.is_some()
}

#[tokio::test]
async fn an_agy_session_is_told_in_its_running_turn_right_behind_the_answer() {
    // Arrange
    let mut agent = AskingAgent::start(
        |root| {
            working_agent()
                .send(permission(801, "Run tests"))
                .expect_message(cancelled(801))
                .expect_request(
                    "correction",
                    "session/prompt",
                    prompt(&correction_of(
                        "approval request \"Run tests\"",
                        " It did not run.",
                    )),
                )
                .write_marker(&root.join("told"))
                .respond("work", json!({"stopReason": "end_turn"}))
                .respond("correction", json!({"stopReason": "end_turn"}))
        },
        agy(),
    )
    .await;
    let waits = agent.custody.wait_admitted(1).await;
    let working = agent.snapshots.borrow().turn;

    // Act
    agent.answer(&waits[0], timed_out());
    agent.until(is_idle).await;

    // Assert: one turn carried the work and the correction.
    let SessionTurn::Running { turn } = working else {
        panic!("the ask came out of a running turn: {working:?}");
    };
    let ended = agent.snapshots.borrow().last_live_turn.clone().unwrap();
    assert_eq!(ended.turn, turn);
    let root = agent.finish().await;
    assert!(root.path().join("told").is_file());
}

#[tokio::test]
async fn an_idle_session_is_told_in_a_new_turn() {
    // Arrange: a question that outlives the turn it was asked in.
    let mut agent = AskingAgent::start(
        |root| {
            working_agent()
                .send(json!({
                    "jsonrpc": "2.0", "id": 801, "method": "elicitation/create",
                    "params": {
                        "mode": "form", "sessionId": SESSION, "message": "Which branch?",
                        "requestedSchema": {
                            "type": "object", "properties": {"note": {"type": "string"}}
                        }
                    }
                }))
                .respond("work", json!({"stopReason": "end_turn"}))
                .expect_message(json!({
                    "jsonrpc": "2.0", "id": 801, "result": {"action": "cancel"}
                }))
                .expect_request(
                    "correction",
                    "session/prompt",
                    prompt(&correction_of("question \"Which branch?\"", "")),
                )
                .write_marker(&root.join("told"))
                .respond("correction", json!({"stopReason": "end_turn"}))
        },
        agy(),
    )
    .await;
    let waits = agent.custody.wait_admitted(1).await;
    agent.until(is_idle).await;
    let first = agent.snapshots.borrow().last_live_turn.clone().unwrap();

    // Act
    agent.answer(
        &waits[0],
        ReplyKind::CentralEnding(ProviderAskEnding::ProviderQuestion {
            ending: HolderEnding::<QuestionAnswer, ProviderCancellation>::TimedOut {},
        }),
    );

    // Assert: a second turn ended.
    agent
        .until(|snapshot| {
            is_idle(snapshot)
                && snapshot
                    .last_live_turn
                    .as_ref()
                    .is_some_and(|ended| ended.turn != first.turn)
        })
        .await;
    let root = agent.finish().await;
    assert!(root.path().join("told").is_file());
}

#[tokio::test]
async fn a_correction_waits_until_no_other_ask_is_open() {
    // Arrange: agy refuses a message while an ask is open, so its script takes
    // the second ask's answer before the message.
    let mut agent = AskingAgent::start(
        |root| {
            working_agent()
                .send(permission(801, "Run tests"))
                .send(permission(802, "Push"))
                .expect_message(cancelled(801))
                .expect_message(answered(
                    802,
                    json!({"outcome": "selected", "optionId": "deny"}),
                ))
                .expect_request(
                    "correction",
                    "session/prompt",
                    prompt(&correction_of(
                        "approval request \"Run tests\"",
                        " It did not run.",
                    )),
                )
                .write_marker(&root.join("told"))
                .respond("work", json!({"stopReason": "end_turn"}))
                .respond("correction", json!({"stopReason": "end_turn"}))
        },
        agy(),
    )
    .await;
    let waits = agent.custody.wait_admitted(2).await;

    // Act
    agent.answer(&waits[0], timed_out());
    agent.let_an_early_message_through().await;
    agent.answer(&waits[1], denied());
    agent.until(is_idle).await;

    // Assert
    let root = agent.finish().await;
    assert!(root.path().join("told").is_file());
}

#[tokio::test]
async fn a_refused_correction_is_kept_and_told_after_the_turn() {
    // Arrange: agy opened another ask, not yet reported, as the message came.
    let text = correction_of("approval request \"Run tests\"", " It did not run.");
    let mut agent = AskingAgent::start(
        |root| {
            working_agent()
                .send(permission(801, "Run tests"))
                .expect_message(cancelled(801))
                .expect_request("refused", "session/prompt", prompt(&text))
                .respond_error_saying("refused", -32603, AGY_ASK_OPEN)
                .respond("work", json!({"stopReason": "end_turn"}))
                .expect_request("correction", "session/prompt", prompt(&text))
                .write_marker(&root.join("told"))
                .respond("correction", json!({"stopReason": "end_turn"}))
        },
        agy(),
    )
    .await;
    let waits = agent.custody.wait_admitted(1).await;
    let SessionTurn::Running { turn: working } = agent.snapshots.borrow().turn else {
        panic!("the ask came out of a running turn");
    };

    // Act
    agent.answer(&waits[0], timed_out());

    // Assert: a second turn carried it.
    agent
        .until(|snapshot| {
            is_idle(snapshot)
                && snapshot
                    .last_live_turn
                    .as_ref()
                    .is_some_and(|ended| ended.turn != working)
        })
        .await;
    let root = agent.finish().await;
    assert!(root.path().join("told").is_file());
}

/// The agent's script after an ask that needs no correction: a message would
/// leave the marker `told`.
fn ends_untold(script: AcpFixtureScript, root: &Path, stop_reason: &str) -> AcpFixtureScript {
    script
        .respond("work", json!({"stopReason": stop_reason}))
        .expect_terminal_request("unwanted", "session/prompt", json!({"sessionId": SESSION}))
        .write_marker(&root.join("told"))
}

#[tokio::test]
async fn a_person_who_denies_leaves_the_programs_own_words() {
    // Arrange
    let mut agent = AskingAgent::start(
        |root| {
            let script = working_agent()
                .send(permission(801, "Run tests"))
                .expect_message(answered(
                    801,
                    json!({"outcome": "selected", "optionId": "deny"}),
                ));
            ends_untold(script, root, "end_turn")
        },
        agy(),
    )
    .await;
    let waits = agent.custody.wait_admitted(1).await;

    // Act
    agent.answer(&waits[0], denied());
    agent.until(is_idle).await;
    agent.let_an_early_message_through().await;

    // Assert
    let root = agent.finish().await;
    assert!(!root.path().join("told").exists());
}

#[tokio::test]
async fn a_stopped_turn_is_answered_cancelled_and_told_nothing() {
    // Arrange
    let mut agent = AskingAgent::start(
        |root| {
            let script = working_agent()
                .send(permission(801, "Run tests"))
                .expect_messages_unordered(vec![
                    json!({
                        "jsonrpc": "2.0", "method": "session/cancel",
                        "params": {"sessionId": SESSION}
                    }),
                    cancelled(801),
                ]);
            ends_untold(script, root, "cancelled")
        },
        agy(),
    )
    .await;
    let waits = agent.custody.wait_admitted(1).await;

    // Act: the owner cancels the turn, and custody answers its ask as stopped.
    let ((), ()) = tokio::join!(agent.cancel_the_work(), async {
        let stopped = agent
            .custody
            .wait_ended_event(MacWaitCause::TurnStopRequested)
            .await;
        assert_eq!(stopped, waits[0]);
        agent.answer(
            &stopped,
            ReplyKind::LocalRefusal(LocalApprovalRefusal::WaitStopped(
                ReplyableStopCause::TurnStopped,
            )),
        );
    });
    agent.until(is_idle).await;
    agent.let_an_early_message_through().await;

    // Assert
    let root = agent.finish().await;
    assert!(!root.path().join("told").exists());
}

#[tokio::test]
async fn claude_reads_the_reason_in_the_answer_and_gets_no_message() {
    // Arrange
    let claude = acp_provider_adapters::ClaudeAcpBehavior::new(
        acp_provider_adapters::ClaudeSkillSource::Annotated,
    );
    let mut agent = AskingAgent::start(
        |root| {
            let script = working_agent()
                .send(permission(801, "Run tests"))
                .expect_message(json!({
                    "jsonrpc": "2.0", "id": 801,
                    "error": {"code": -32000, "message": "No answer: this approval request timed \
                        out after 1 hour. Nobody refused it. It did not run. You may ask again if \
                        you still need it."}
                }));
            ends_untold(script, root, "end_turn")
        },
        Arc::new(claude),
    )
    .await;
    let waits = agent.custody.wait_admitted(1).await;

    // Act
    agent.answer(&waits[0], timed_out());
    agent.until(is_idle).await;
    agent.let_an_early_message_through().await;

    // Assert
    let root = agent.finish().await;
    assert!(!root.path().join("told").exists());
}
