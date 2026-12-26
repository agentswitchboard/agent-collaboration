//! A managed Claude placement can appear while an unbound close is at Central.
use super::{Action, Ending, Scenario, daily_driver_fixture::frames, faults::Case, run};
use crate::collaboration_runtime::application_composition::saved_session_control;
use crate::external_provider_runtime::acp_scripted_fixture::AcpFixtureScript;
use collaboration_contracts::{MachineIdentity, RouterIdentity};
use collaboration_protocol::{
    ConversationCloseRequest, ConversationLoadRequest, ConversationOperationSettlement,
    ConversationOperationWaitOutput, ConversationOperationWaitRequest, OperationId,
    PositiveSeconds, ProviderIdentity,
};
use collaboration_runtime::{EndpointDirectory, NativeControlBackend, UnmaterializedThreadHolder};
use collaboration_service::collaboration_application::ConversationOperations;
use provider_session_machines::session_lifecycle_machine::SessionLifecycle;
use serde_json::{Value, json};
use std::{path::Path, sync::Arc};
use switchboard_session_registration::SessionControlCaller;
use switchboard_session_store_contracts::SessionDesiredState;

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum ClosePath {
    Command,
    Conversation,
    ReopenedBeforeRelease,
}

#[tokio::test]
async fn command_close_releases_a_worker_loaded_during_the_save() {
    Box::pin(run(Scenario::LoadDuringClose(ClosePath::Command))).await;
}

#[tokio::test]
async fn conversation_close_releases_a_worker_loaded_during_the_save() {
    Box::pin(run(Scenario::LoadDuringClose(ClosePath::Conversation))).await;
}

#[tokio::test]
async fn a_reopen_saved_before_release_keeps_the_loaded_worker() {
    Box::pin(run(Scenario::LoadDuringClose(
        ClosePath::ReopenedBeforeRelease,
    )))
    .await;
}

impl ClosePath {
    pub(super) fn script(
        self,
        start: AcpFixtureScript,
        modes: Value,
        path: &Path,
    ) -> crate::ExternalProviderLaunch {
        let parent = json!({"sessionId":"main-session"});
        let loaded = start
            .expect_recorded_request("load", "session/load", parent.clone(), path)
            .respond("load", json!({"modes":modes}));
        let end = if self == Self::ReopenedBeforeRelease {
            loaded
        } else {
            loaded
                .expect_recorded_request("close", "session/close", parent, path)
                .respond("close", json!({}))
        };
        end.record_diagnostics(path.with_extension("error"))
            .launch()
    }
}

impl Case<'_> {
    fn conversations(&self) -> ConversationOperations {
        let id = self.parent.endpoint.service_id.clone();
        let identity = RouterIdentity::new(
            id.clone(),
            "019c0000-0000-7000-8000-00000000a002"
                .to_owned()
                .try_into()
                .unwrap(),
            None,
            MachineIdentity::new(id.clone(), Some("close-fixture")).unwrap(),
        )
        .unwrap();
        let control = saved_session_control(
            self.supervisor.registration_slot(),
            Arc::new(UnmaterializedThreadHolder::new()),
            "codex-acp.sock".to_owned().try_into().unwrap(),
            NativeControlBackend {
                endpoint: serde_json::from_value(
                    json!({"serviceId":id,"endpointId":"codex-local"}),
                )
                .unwrap(),
                gate: Default::default(),
                codex_home: Default::default(),
            },
            Some(self.supervisor),
            Some(self.supervisor.services.owner_hub.clone()),
            self.supervisor.services.clock.clone(),
        );
        ConversationOperations::new(
            identity,
            Some(self.adapter.supervisor.clone()),
            Some(self.adapter.restore_store.clone()),
            None,
            EndpointDirectory::new(id),
        )
        .with_saved_session_control(control)
    }

    async fn close_unbound(&self, path: ClosePath) {
        if path == ClosePath::Conversation {
            let actor = self.adapter.local_owner.clone();
            self.conversations()
                .conversation_close(ConversationCloseRequest {
                    operation_id: OperationId::generate(),
                    target: self.parent.clone(),
                    generation: None,
                    requested_by: actor.clone(),
                    approver: actor,
                })
                .await
                .unwrap();
        } else {
            let reply = self.send(Action::CloseSession).await;
            assert!(matches!(reply, Ending::Closed { .. }), "{reply:?}");
        }
    }

    async fn load_before_close_is_saved(&self) {
        let record = self
            .store
            .lock()
            .await
            .session_record(self.parent)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(record.desired_state, SessionDesiredState::Open);
        let operation_id = OperationId::generate();
        self.supervisor
            .load(ConversationLoadRequest {
                operation_id: operation_id.clone(),
                target: self.parent.clone(),
                generation: None,
                working_directory: record.working_directory,
                requested_policy: record.requested_policy,
                requested_by: record.created_by,
                approver: record.approver,
            })
            .await
            .unwrap();
        let answer = self
            .supervisor
            .wait(ConversationOperationWaitRequest {
                operation_id,
                timeout_seconds: PositiveSeconds::try_from(30).unwrap(),
            })
            .await
            .unwrap();
        assert!(
            matches!(answer.output, ConversationOperationWaitOutput::Available {
            settlement: ConversationOperationSettlement::Loaded {ref target, ..}
        } if target == self.parent),
            "{answer:?}"
        );
        assert!(self.supervisor.live_binding(self.parent).is_some());
        assert!(matches!(
            self.supervisor
                .owner_session_snapshot(self.parent)
                .unwrap()
                .lifecycle,
            SessionLifecycle::Live { .. }
        ));
    }

    pub(super) async fn load_during_close(&self, path: ClosePath) {
        assert!(self.supervisor.live_binding(self.parent).is_none());
        let slot = self.supervisor.registration_slot();
        let registrar = slot.get().unwrap();
        let (central, mirror) = registrar.hold_before_close_mirror_for_test();
        let reopen = path == ClosePath::ReopenedBeforeRelease;
        let after_save = reopen.then(|| registrar.hold_after_close_save_for_test());
        let mut close = std::pin::pin!(self.close_unbound(path));
        tokio::select! {
            answer = central => answer.unwrap(),
            () = &mut close => panic!("close returned before the mirror was saved"),
        }
        self.load_before_close_is_saved().await;
        mirror.send(()).unwrap();
        if let Some((saved, release)) = after_save {
            tokio::select! {
                answer = saved => answer.unwrap(),
                () = &mut close => panic!("close missed the release boundary"),
            }
            registrar
                .reopen_registered_session(self.parent, SessionControlCaller::RouterOperator)
                .await
                .unwrap();
            release.send(()).unwrap();
        }
        close.await;
        // Reconciliation admits a tracked close. Wait for its actual result.
        let mut completions = self.supervisor.subscribe_completions();
        while !self.supervisor.live_operation_ids().is_empty() {
            completions.changed().await.unwrap();
        }
        let state = registrar
            .session_desired_state(self.parent)
            .await
            .unwrap()
            .unwrap();
        let board = ProviderIdentity::session_to_board(self.parent).unwrap();
        let published = self.supervisor.services.owner_hub.live_state(&board).await;
        let binding = self.supervisor.live_binding(self.parent);
        let owner = self.supervisor.owner_session_snapshot(self.parent);
        if reopen {
            assert_eq!(state, SessionDesiredState::Open);
            assert!(binding.is_some());
            assert!(matches!(
                owner.unwrap().lifecycle,
                SessionLifecycle::Live { .. }
            ));
            assert_ne!(published, Some(session_event_model::SessionState::Closed));
        } else {
            assert!(matches!(state, SessionDesiredState::Closed { .. }));
            assert!(binding.is_none(), "managed Claude still has a placement");
            assert!(owner.is_none_or(|snapshot| matches!(
                snapshot.lifecycle,
                SessionLifecycle::NotLoaded { .. }
            )));
            assert_eq!(published, Some(session_event_model::SessionState::Closed));
        }
        let requests = frames(self.path);
        assert_eq!(
            requests
                .iter()
                .filter(|f| f["method"] == "session/load")
                .count(),
            1
        );
        assert_eq!(
            requests
                .iter()
                .filter(|f| f["method"] == "session/close")
                .count(),
            usize::from(!reopen)
        );
    }
}
