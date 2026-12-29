//! Deterministic custody peer. Exercises the production binding, queue and reply table.
#![cfg_attr(
    not(test),
    expect(
        clippy::expect_used,
        reason = "invalid fixture values must fail test-support consumers immediately"
    )
)]
use approval_request_protocol::{
    DecidedBy, HolderEnding, OfferedOptionId, QuestionAnswer, ToolRequestOffer,
};
use codex_acp_adapter::{CodexApprovalAttachment, CodexApprovalHarness, CodexApprovals};
use std::sync::Arc;
use switchboard_approval_ports::{
    ApprovalAsk, ApprovalCustodyPort, ApprovalHarnessPort, CustodyApprovalValues,
    LocalApprovalRefusal, MacWaitCause, MacWaitEnded, ProviderAskEnding, ProviderAskOffer,
    ReplyHandleUnavailable, ReplyKind, ReplySubmissionKind, ReplyableStopCause, WaitingRequestId,
    approval_value_builders,
};
use tokio::sync::mpsc;

const ID: &str = "019f0000-0000-7000-8000-00000000cabc";

pub struct NativeApprovalPeer {
    pub asks: mpsc::UnboundedReceiver<ApprovalAsk>,
    pub ends: mpsc::UnboundedReceiver<(WaitingRequestId, MacWaitCause)>,
    custody: Arc<PeerCustody>,
}
struct PeerCustody {
    values: CustodyApprovalValues,
    harness: Arc<CodexApprovalHarness>,
    asks: mpsc::UnboundedSender<ApprovalAsk>,
    ends: mpsc::UnboundedSender<(WaitingRequestId, MacWaitCause)>,
}
impl ApprovalCustodyPort for PeerCustody {
    fn admit_ask(&self, ask: ApprovalAsk) {
        let _ = self.asks.send(ask);
    }
    fn wait_ended(&self, event: MacWaitEnded) {
        let (wait, cause) = event.into_parts();
        if cause == MacWaitCause::TurnStopRequested {
            let submission = self.values.started_reply_submission(
                wait.clone(),
                ReplyKind::LocalRefusal(LocalApprovalRefusal::WaitStopped(
                    ReplyableStopCause::TurnStopped,
                )),
            );
            self.harness.submit_started_reply(submission);
        } else {
            self.harness
                .revoke_wait_binding(self.values.revoke_wait_binding(wait.clone()));
            self.harness
                .release_unstarted_wait(self.values.release_unstarted_wait(wait.clone()));
        }
        let _ = self.ends.send((wait, cause));
    }
    fn reply_handle_unavailable(&self, observation: ReplyHandleUnavailable) {
        let wait = observation.into_waiting_request();
        self.harness
            .revoke_wait_binding(self.values.revoke_wait_binding(wait.clone()));
        self.harness
            .release_unstarted_wait(self.values.release_unstarted_wait(wait));
    }
}
impl NativeApprovalPeer {
    pub fn approval_offer(ask: &ApprovalAsk) -> Option<&ToolRequestOffer> {
        match ask.offer() {
            ProviderAskOffer::ToolRequest { offer } => Some(offer),
            ProviderAskOffer::ProviderApproval { .. }
            | ProviderAskOffer::ProviderQuestion { .. } => None,
        }
    }

    pub fn attach(registry: &CodexApprovals, clock: Arc<dyn router_clock::RuntimeClock>) -> Self {
        let (harness, values, owner) = approval_value_builders();
        let harness = Arc::new(CodexApprovalHarness::new(Arc::new(harness)));
        let (send_ask, asks) = mpsc::unbounded_channel();
        let (send_end, ends) = mpsc::unbounded_channel();
        let custody = Arc::new(PeerCustody {
            values,
            harness: harness.clone(),
            asks: send_ask,
            ends: send_end,
        });
        let register = harness.clone();
        let retire = harness.clone();
        let binding = owner.allocate_session_binding(ID.parse().expect("valid fixture ID"));
        let closing = binding.clone();
        registry
            .attach(
                serde_json::from_value(
                    serde_json::json!({"serviceId":ID,"endpointId":"codex-local"}),
                )
                .expect("fixture endpoint"),
                CodexApprovalAttachment::new(
                    harness,
                    custody.clone(),
                    clock,
                    move |_, thread, _| register.register_binding(thread, binding.clone()),
                    move |_, thread, _| retire.retire_binding(thread, &closing),
                ),
            )
            .expect("install fixture approval attachment");
        Self {
            asks,
            ends,
            custody,
        }
    }
    pub fn submit(&self, ask: &ApprovalAsk, reply: ReplyKind) -> ReplySubmissionKind {
        self.custody
            .harness
            .submit_started_reply(
                self.custody
                    .values
                    .started_reply_submission(ask.waiting_request().clone(), reply),
            )
            .kind()
    }
    pub fn decide(&self, ask: &ApprovalAsk, option: u8) -> ReplySubmissionKind {
        self.submit(
            ask,
            ReplyKind::CentralEnding(ProviderAskEnding::ProviderApproval {
                ending: HolderEnding::Decided {
                    answer: OfferedOptionId::new(option).expect("fixture option"),
                    by: actor(),
                },
            }),
        )
    }
    pub fn answer(&self, ask: &ApprovalAsk, answer: QuestionAnswer) -> ReplySubmissionKind {
        self.submit(
            ask,
            ReplyKind::CentralEnding(ProviderAskEnding::ProviderQuestion {
                ending: HolderEnding::Decided {
                    answer,
                    by: actor(),
                },
            }),
        )
    }
    pub fn expire(&self, ask: &ApprovalAsk) -> ReplySubmissionKind {
        self.submit(
            ask,
            ReplyKind::CentralEnding(ProviderAskEnding::ProviderApproval {
                ending: HolderEnding::TimedOut {},
            }),
        )
    }
}
fn actor() -> DecidedBy {
    DecidedBy::Session {
        session: ID.parse().expect("valid fixture ID"),
    }
}
