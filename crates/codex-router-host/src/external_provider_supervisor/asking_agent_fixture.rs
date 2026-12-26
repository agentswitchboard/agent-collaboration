#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! One session under the real owner whose scripted agent asks for permission
//! while it works. The script takes each frame only in the stated order, and
//! custody is scripted, so a case ends an ask exactly when it means to.

use std::{path::Path, sync::Arc};

use acp_client_runtime::{
    ProviderBehavior,
    approval_bridge::{AcpApprovalCustodyAttachment, AcpApprovalHarness},
    approval_bridge_support::ScriptedCustody,
};
use approval_request_protocol::{DecidedBy, HolderEnding, OfferedOptionId, ProviderCancellation};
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
use router_clock::ManualClock;
use serde_json::{Value, json};
use switchboard_approval_ports::{
    ApprovalCustodyPort, ApprovalHarnessPort as _, CustodyApprovalValues, LocalSessionBindingId,
    ProviderAskEnding, ReplyKind, SessionBindingCustodyPort, WaitingRequestId,
    approval_value_builders,
};
use switchboard_session_store::ProviderOperationStore;
use switchboard_session_store_contracts::{ProviderOperationAdmission, ProviderSessionRecord};
use tokio::sync::Mutex;

use crate::{ExternalProviderSupervisor, provider_test_support::AcpFixtureScript};

pub(super) const SESSION: &str = "unanswered-session";
const WORK: &str = "do the work";
/// Runtime turns in which a message sent too early would reach the agent.
const TURNS_FOR_AN_EARLY_MESSAGE: u32 = 512;

/// agy 1.6.4's refusal of a prompt while one of its asks is open.
pub(super) const AGY_ASK_OPEN: &str = "Can't add this prompt to session unanswered-session: the running \
     prompt is waiting for a permission or question answer; answer it or send session/cancel, \
     then send this prompt again";

struct NoBindingRecord;
impl SessionBindingCustodyPort for NoBindingRecord {
    type ManagedAssociation = SessionRef;
    fn register_session_binding(&self, _: LocalSessionBindingId, _: SessionRef) {}
    fn retire_session_binding(&self, _: LocalSessionBindingId) {}
}

pub(super) struct AskingAgent {
    root: tempfile::TempDir,
    pub(super) supervisor: Arc<ExternalProviderSupervisor>,
    pub(super) target: SessionRef,
    pub(super) clock: Arc<ManualClock>,
    /// The prompt operation the agent works on.
    work: OperationId,
    pub(super) custody: Arc<ScriptedCustody>,
    harness: Arc<AcpApprovalHarness>,
    custody_values: CustodyApprovalValues,
    pub(super) snapshots: tokio::sync::watch::Receiver<SessionSnapshot>,
}

/// The agent's script up to the prompt that starts its work.
pub(super) fn working_agent() -> AcpFixtureScript {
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

pub(super) fn prompt(text: &str) -> Value {
    json!({"sessionId": SESSION, "prompt": [{"type": "text", "text": text}]})
}

pub(super) fn permission(id: u64, title: &str) -> Value {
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

pub(super) fn answered(id: u64, outcome: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": {"outcome": outcome}})
}

pub(super) fn cancelled(id: u64) -> Value {
    answered(id, json!({"outcome": "cancelled"}))
}

pub(super) fn permission_ending(
    ending: HolderEnding<OfferedOptionId, ProviderCancellation>,
) -> ReplyKind {
    ReplyKind::CentralEnding(ProviderAskEnding::ProviderApproval { ending })
}

pub(super) fn denied() -> ReplyKind {
    permission_ending(HolderEnding::Decided {
        answer: OfferedOptionId::new(2).unwrap(),
        by: DecidedBy::Person {
            person_id: "01900000-0000-7000-8000-000000000099".parse().unwrap(),
        },
    })
}

pub(super) fn timed_out() -> ReplyKind {
    permission_ending(HolderEnding::TimedOut {})
}

impl AskingAgent {
    /// Loads the session under the real owner, with approval custody attached
    /// as the Host attaches it, and starts the agent's work.
    pub(super) async fn start(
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
            desired_state: Default::default(),
            account_profile_id: None,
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
                clock.clone(),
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
            clock,
            work,
            custody,
            harness,
            custody_values,
            snapshots: owner.snapshots(),
        }
    }

    pub(super) fn answer(&self, wait: &WaitingRequestId, reply: ReplyKind) {
        let _handed_over = self.harness.submit_started_reply(
            self.custody_values
                .started_reply_submission(wait.clone(), reply),
        );
    }

    pub(super) async fn cancel_the_work(&self) {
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

    pub(super) async fn until(&mut self, condition: impl FnMut(&SessionSnapshot) -> bool) {
        let _snapshot = self.snapshots.wait_for(condition).await.unwrap();
    }

    /// Gives a message that should not go out yet the time to go out.
    pub(super) async fn let_an_early_message_through(&self) {
        for _ in 0..TURNS_FOR_AN_EARLY_MESSAGE {
            tokio::task::yield_now().await;
        }
    }

    /// Stops the agent, whose script must have met no frame it did not expect.
    pub(super) async fn finish(self) -> tempfile::TempDir {
        self.supervisor.shutdown().await.unwrap();
        let unexpected = std::fs::read_to_string(self.root.path().join("unexpected-frame"));
        assert!(unexpected.is_err(), "unexpected frame: {unexpected:?}");
        self.root
    }
}

pub(super) fn agy() -> Arc<dyn ProviderBehavior> {
    Arc::new(acp_provider_adapters::AntigravityAcpBehavior::default())
}

pub(super) fn is_idle(snapshot: &SessionSnapshot) -> bool {
    snapshot.turn == SessionTurn::Idle && snapshot.last_live_turn.is_some()
}
