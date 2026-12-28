#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! T-0185, fix 3: agy refuses a prompt while one of its asks is open. That is
//! "not now", so a message for the session waits for the answer and is then
//! told; nobody hears that the session can't be steered.

use std::{sync::Arc, time::Duration};

use collaboration_protocol::MachineLabel;
use router_clock::RuntimeClock as _;
use serde_json::json;
use state_machine_core::StateMachine as _;
use switchboard_machine_core_store::{
    DirectHandoff, DirectHandoffChange, HandoffCommit, InboxDecision, InboxOfferExpiry, InboxStore,
    MachineLocalStore,
};
use switchboard_message_custody::{
    handover::{DirectHandoffMachine, Handoff, HandoffEvent},
    handover_notice::{
        ClaimedNotice, ManagedNoticePort as _, NoticeAttemptId, NoticeAuthority,
        SessionRef as MailSessionRef,
    },
    wake_handover::{MessageDelivery as WakeMode, WakeHandoverOutcome},
};
use workspace_ids::MessageId;
use workspace_model::central_mail::{MessageBody, MessageDelivery, MessageRecord};

use super::{
    ManagedAcpNoticeAdapter,
    asking_agent_fixture::{
        AGY_ASK_OPEN, AskingAgent, SESSION, agy, answered, denied, is_idle, permission,
        working_agent,
    },
};
use crate::{
    composite_wake_delivery::WakeTierOutcome,
    provider_test_support::AcpFixtureScript,
    push_delivery_test_support::{MACHINE, mail_target_for, wake_request_for},
};

/// agy refuses the first prompt because its ask is open. Once that has its
/// answer it takes the next one into the same turn.
fn takes_a_message_after_the_answer() -> AcpFixtureScript {
    let message = json!({"sessionId": SESSION});
    working_agent()
        .send(permission(801, "Run tests"))
        .expect_request("early", "session/prompt", message.clone())
        .respond_error_saying("early", -32603, AGY_ASK_OPEN)
        .expect_message(answered(
            801,
            json!({"outcome": "selected", "optionId": "deny"}),
        ))
        .expect_request("later", "session/prompt", message)
        .respond("work", json!({"stopReason": "end_turn"}))
        .respond("later", json!({"stopReason": "end_turn"}))
}

/// One direct message in the Mac's own store, told by the production handover.
struct KeptMessage {
    store: InboxStore,
    id: MessageId,
    target: MailSessionRef,
}

impl KeptMessage {
    async fn arrive(agent: &AskingAgent, root: &std::path::Path) -> Self {
        let mut store = InboxStore::new(
            MachineLocalStore::open(&root.join("machine_local.sqlite"))
                .await
                .unwrap(),
        );
        let now = agent.clock.utc_now();
        let id: MessageId = "019f0000-0000-7000-8000-000000000001".parse().unwrap();
        let target = mail_target_for(MACHINE, SESSION);
        let message = MessageRecord::queued_central(
            id.clone(),
            target.clone(),
            MessageBody::Direct {
                body: "ship it".to_owned().try_into().unwrap(),
                delivery: MessageDelivery::Auto,
                reply_to: None,
            },
            now,
        );
        let expires = now + chrono::TimeDelta::minutes(15);
        let _recorded = store
            .record_delivery(
                &message,
                InboxDecision::Accepted,
                now.timestamp_millis(),
                InboxOfferExpiry::DirectWithExpiry(expires),
            )
            .await
            .unwrap();
        store
            .mark_receipt_confirmed(&id, now.timestamp_millis())
            .await
            .unwrap();
        Self { store, id, target }
    }

    async fn commit(&mut self, agent: &AskingAgent, event: HandoffEvent) -> DirectHandoff {
        let row = self
            .store
            .scan_direct_handoffs()
            .await
            .unwrap()
            .healthy
            .remove(0);
        let (next, _) = DirectHandoffMachine::transition(&Handoff::from(&row), event).unwrap();
        let change = DirectHandoffChange {
            message_id: row.message_id.clone(),
            expected: row.handoff,
            next: next.phase,
        };
        assert_eq!(
            self.store
                .compare_and_set_direct_handoffs(&row.target, &[change], agent.clock.utc_now())
                .await
                .unwrap(),
            HandoffCommit::Committed
        );
        next.phase
    }

    /// One minute mark: the notice is offered to the session's real run.
    async fn mark(
        &mut self,
        agent: &AskingAgent,
        adapter: &ManagedAcpNoticeAdapter,
    ) -> DirectHandoff {
        let now = agent.clock.utc_now();
        let attempt = NoticeAttemptId::mint(now);
        let writing = self
            .commit(agent, HandoffEvent::EligibleAtMark { attempt, now })
            .await;
        assert_eq!(writing, DirectHandoff::Writing { attempt });
        let notice = ClaimedNotice::new(
            self.target.clone(),
            attempt,
            vec![self.id.clone()],
            agent.clock.monotonic_now().after(Duration::from_secs(60)),
            now + chrono::TimeDelta::minutes(1),
            Arc::new(NoticeAuthority::new()),
        )
        .unwrap();
        let outcome = adapter
            .ready(&self.target)
            .await
            .unwrap()
            .offer(notice)
            .await;
        self.commit(
            agent,
            HandoffEvent::WriteFinished {
                attempt,
                outcome,
                now,
            },
        )
        .await
    }

    async fn is_readable(&mut self) -> bool {
        let found = self
            .store
            .direct_inbox_message(&self.target, &self.id)
            .await;
        found.unwrap().healthy.is_some()
    }
}

#[tokio::test]
async fn a_direct_message_waits_for_the_answer_and_stays_readable() {
    // Arrange: agy works and waits for the answer to its ask.
    let mut agent = AskingAgent::start(|_| takes_a_message_after_the_answer(), agy()).await;
    let waits = agent.custody.wait_admitted(1).await;
    let mail = tempfile::tempdir().unwrap();
    let mut message = KeptMessage::arrive(&agent, mail.path()).await;
    let adapter =
        ManagedAcpNoticeAdapter::new(Arc::clone(&agent.supervisor), MACHINE.parse().unwrap());

    // Act and assert: refused for now, so it waits, and its text can be read.
    assert_eq!(message.mark(&agent, &adapter).await, DirectHandoff::Waiting);
    assert!(message.is_readable().await);

    // Act and assert: once the ask has its answer, the next mark tells it.
    agent.answer(&waits[0], denied());
    agent.clock.advance(Duration::from_secs(60)).unwrap();
    let told = message.mark(&agent, &adapter).await;
    assert!(matches!(told, DirectHandoff::Seen { .. }), "{told:?}");
    agent.until(is_idle).await;
    let _root = agent.finish().await;
}

#[tokio::test]
async fn a_wake_that_may_only_steer_waits_for_the_answer_too() {
    // Arrange
    let mut agent = AskingAgent::start(|_| takes_a_message_after_the_answer(), agy()).await;
    let waits = agent.custody.wait_admitted(1).await;
    let machine_label = MachineLabel::try_from("Build Mac".to_owned()).unwrap();
    let tier = agent
        .supervisor
        .wake_delivery_tier(MACHINE.parse().unwrap(), machine_label);
    let wake = wake_request_for(SESSION, WakeMode::Steer);

    // Act and assert
    assert_eq!(
        tier.offer_wake(&wake).await,
        WakeTierOutcome::Handled(Ok(WakeHandoverOutcome::Deferred))
    );
    agent.answer(&waits[0], denied());
    assert_eq!(
        tier.offer_wake(&wake).await,
        WakeTierOutcome::Handled(Ok(WakeHandoverOutcome::Accepted {
            accepted_at: agent.clock.utc_now()
        }))
    );
    agent.until(is_idle).await;
    let _root = agent.finish().await;
}
