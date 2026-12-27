#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Thin Host wiring connecting the session-log turn-fact observer, Codex prompt lifecycle,
//! startup repair, delegate-parent resolution, titles, and silent outbox submission to
//! `collaboration_runtime::helper_turn_notifier` (T-0286).

use crate::delegate_parent_resolution::{
    ResolvedDelegateParent, provider_session_target, resolve_delegate_parent,
    resolve_remote_parent_from_credentials,
};
use codex_acp_adapter::{CodexPromptTurnEnded, CodexPromptTurnObserver};
use collaboration_protocol::UuidIdentity;
use collaboration_runtime::helper_turn_notifier::{
    HelperParentLookup, HelperParentResolution, HelperTurnFact, HelperTurnNoticePorts,
    HelperTurnNoticeWrite, HelperTurnNotifier, NotifierFuture,
};
use router_clock::RuntimeClock;
use std::sync::{Arc, Weak};
use switchboard_coordination_ports::message_tools::{
    DirectMessageWrite, MessageUnitPort, SessionId, SessionRef,
};
use switchboard_message_system::{FrontRefusal, MessageFront};
use switchboard_session_events::{
    ObservedTurnFact, RepairedTurn, SessionLogKey, SessionLogWriter, SessionTurnFactObserver,
};
use switchboard_session_store::ProviderOperationStore;
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

/// Non-blocking bridge from `ProviderSessionEventHub`'s post-save turn-fact observer to the
/// single `HelperTurnNotifier` task.
pub(crate) struct HubTurnFactBridge(pub(crate) HelperTurnNotifier);

impl SessionTurnFactObserver for HubTurnFactBridge {
    fn observe_turn_fact(&self, session: &message_board::SessionRef, fact: ObservedTurnFact) {
        let session_id = session.session_id.as_str().to_owned();
        let mapped = match fact {
            ObservedTurnFact::TurnStarted {
                turn_id,
                input_id,
                started_at_ms,
            } => HelperTurnFact::TurnStarted {
                session_id,
                turn_id,
                input_id: Some(input_id),
                started_at_ms,
            },
            ObservedTurnFact::InputAccepted { turn_id, input_id } => {
                HelperTurnFact::InputAccepted {
                    session_id,
                    turn_id,
                    input_id,
                }
            }
            ObservedTurnFact::TurnEnded {
                turn_id,
                outcome,
                at_ms,
            } => HelperTurnFact::TurnEnded {
                session_id,
                turn_id,
                outcome: outcome.into(),
                at_ms,
            },
            ObservedTurnFact::PreviousTurnEnded {
                turn_id,
                outcome,
                at_ms,
            } => HelperTurnFact::PreviousTurnEnded {
                session_id,
                turn_id,
                outcome: outcome.into(),
                at_ms,
            },
        };
        self.0.observe_fact(mapped);
    }
}

/// Non-blocking bridge from `codex-acp-adapter`'s Router-prompted turn lifecycle to the same
/// `HelperTurnNotifier` task.
pub(crate) struct CodexPromptTurnBridge {
    notifier: HelperTurnNotifier,
    clock: Arc<dyn RuntimeClock>,
}

impl CodexPromptTurnBridge {
    pub(crate) fn new(notifier: HelperTurnNotifier, clock: Arc<dyn RuntimeClock>) -> Self {
        Self { notifier, clock }
    }
}

impl CodexPromptTurnObserver for CodexPromptTurnBridge {
    fn observe_turn_started(&self, session_id: String, turn_id: String) {
        let started_at_ms = self.clock.utc_now().timestamp_millis();
        self.notifier.observe_fact(HelperTurnFact::TurnStarted {
            session_id,
            turn_id,
            input_id: None,
            started_at_ms,
        });
    }

    fn observe_turn_ended(&self, ended: CodexPromptTurnEnded) {
        let at_ms = self.clock.utc_now().timestamp_millis();
        self.notifier.observe_fact(HelperTurnFact::TurnEnded {
            session_id: ended.session_id,
            turn_id: ended.turn_id,
            outcome: ended.outcome.into(),
            at_ms,
        });
    }
}

/// Feeds every open turn closed by `repair_open_work` at startup into the notifier.
pub(crate) fn feed_repaired_turns(notifier: &HelperTurnNotifier, turns: &[RepairedTurn]) {
    for turn in turns {
        let session_id = turn
            .session
            .hub_session()
            .map_or_else(|| turn.session.as_str(), |(_, _, session_id)| session_id);
        notifier.observe_restart_interrupted(
            session_id.to_owned(),
            turn.turn_id.as_str().to_owned(),
            turn.started_at_ms,
        );
    }
}

/// Host port implementation wiring `ProviderOperationStore`, `NoticeCredentials`,
/// `SessionLogWriter`, and `MessageFront` into `HelperTurnNotifierTask`.
pub(crate) struct HostHelperTurnNoticePorts {
    store: Weak<Mutex<ProviderOperationStore>>,
    service_id: UuidIdentity,
    front: MessageFront,
    credentials: crate::external_provider_supervisor::NoticeCredentials,
    session_log: Arc<SessionLogWriter>,
    stop_waiting: CancellationToken,
}

impl HostHelperTurnNoticePorts {
    pub(crate) fn new(
        store: Weak<Mutex<ProviderOperationStore>>,
        service_id: UuidIdentity,
        front: MessageFront,
        credentials: crate::external_provider_supervisor::NoticeCredentials,
        session_log: Arc<SessionLogWriter>,
        stop_waiting: CancellationToken,
    ) -> Self {
        Self {
            store,
            service_id,
            front,
            credentials,
            session_log,
            stop_waiting,
        }
    }

    async fn wait_for_front_unless_stopping(&self, stopping: bool) {
        if stopping || self.stop_waiting.is_cancelled() {
            return;
        }
        tokio::select! {
            biased;
            () = self.stop_waiting.cancelled() => {}
            () = self.front.wait_until_settled() => {}
        }
    }
}

impl HelperTurnNoticePorts for HostHelperTurnNoticePorts {
    fn resolve_parent<'call>(
        &'call self,
        session_id: &'call str,
        stopping: bool,
    ) -> NotifierFuture<'call, HelperParentResolution> {
        Box::pin(async move {
            let Some(store) = self.store.upgrade() else {
                return HelperParentResolution::NotApplicable;
            };
            self.wait_for_front_unless_stopping(stopping).await;
            let machine_id = match self.front.forwarding_machine() {
                Ok(machine) => machine,
                Err(FrontRefusal::NotEnrolled | FrontRefusal::ShuttingDown) => {
                    return HelperParentResolution::NotApplicable;
                }
                Err(reason) => return HelperParentResolution::Unreadable(format!("{reason:?}")),
            };
            let Ok(parsed_session) = SessionId::try_from(session_id.to_owned()) else {
                return HelperParentResolution::NotApplicable;
            };
            let helper = SessionRef {
                machine_id: machine_id.clone(),
                session_id: parsed_session,
            };
            let resolved = resolve_delegate_parent(
                &store,
                &self.service_id,
                &machine_id,
                &helper,
                |central| async move {
                    resolve_remote_parent_from_credentials(&self.credentials, &central).await
                },
            )
            .await;
            match resolved {
                Ok(ResolvedDelegateParent::Session(parent)) => HelperParentResolution::Resolved {
                    helper,
                    parent: HelperParentLookup::Session(parent),
                },
                Ok(
                    ResolvedDelegateParent::Human
                    | ResolvedDelegateParent::None
                    | ResolvedDelegateParent::SelfParent,
                ) => HelperParentResolution::Resolved {
                    helper,
                    parent: HelperParentLookup::NoneOrPerson,
                },
                Err(error) => HelperParentResolution::Unreadable(error.to_string()),
            }
        })
    }

    fn helper_title<'call>(
        &'call self,
        session_id: &'call str,
    ) -> NotifierFuture<'call, Option<String>> {
        Box::pin(async move {
            let store = self.store.upgrade()?;
            let machine_id = self.front.forwarding_machine().ok()?;
            let parsed_session = SessionId::try_from(session_id.to_owned()).ok()?;
            let helper = SessionRef {
                machine_id: machine_id.clone(),
                session_id: parsed_session,
            };
            let target = provider_session_target(&store, &self.service_id, &machine_id, &helper)
                .await
                .ok()??;
            let key = SessionLogKey::for_hub_session(
                &String::from(target.endpoint.service_id),
                &String::from(target.endpoint.endpoint_id),
                &String::from(target.session_id),
            );
            self.session_log
                .latest_title(&key)
                .await
                .ok()
                .flatten()
                .map(|stored| stored.title)
        })
    }

    fn send_notice<'call>(
        &'call self,
        write: HelperTurnNoticeWrite,
        stopping: bool,
    ) -> NotifierFuture<'call, Result<(), String>> {
        Box::pin(async move {
            self.wait_for_front_unless_stopping(stopping).await;
            self.front
                .submit_silent(
                    &write.helper,
                    DirectMessageWrite {
                        request_id: write.request_id,
                        to: write.parent,
                        body: write.body,
                    },
                )
                .await
                .map(|_| ())
                .map_err(|refusal| format!("{refusal:?}"))
        })
    }
}
