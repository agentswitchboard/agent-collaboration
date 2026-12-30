//! Fork failures at the command, supervisor, registration and ACP boundaries.
use super::{
    Action, CommandRequest, CommandResponse, Ending, Reason, Scenario, SessionCommandPort,
    SessionMcpTokenRegistry,
    daily_driver_fixture::frames,
    faults::{Case, take_down},
    run,
};
use crate::external_provider_runtime::acp_scripted_fixture::AcpFixtureScript;
use crate::session_mcp_token_adapter::HostTokenCustody;
use crate::session_mcp_token_port::{
    GenerationTokenLeaseGuard, PendingCreateTokenGuard, SessionMcpTokenCustodyPort,
};
use collaboration_protocol::{EndpointRef, OperationId, SessionRef};
use provider_session_machines::harness_lifecycle::McpSessionAuth;
use serde_json::json;
use sqlx::Connection;
use std::path::Path;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use switchboard_harness_controller::external_provider_supervisor::harness_connection::ForkReply;
use switchboard_session_calls::CommandNextMove;
use switchboard_session_payloads::CommandReceiptState;

#[derive(Clone, Copy)]
pub(super) enum Failure {
    RecordRead,
    CompactRecord,
    Unbounded,
    NoRegistrar,
    Admission,
    NoRuntime,
    NoTokens,
    Mint,
    NoMode,
    ChangedLink,
    LaunchSave,
    AgentError,
    AgentExit,
    MalformedResult,
    ModeError,
    ModeExit,
    InvalidId,
    ParentId,
    EmptyId,
}

#[tokio::test]
async fn compact_refuses_a_missing_or_unreadable_record_before_dispatch() {
    Box::pin(run(Scenario::ForkFailure(Failure::CompactRecord))).await;
}
#[tokio::test]
async fn unreadable_parent_refuses_before_dispatch() {
    Box::pin(run(Scenario::ForkFailure(Failure::RecordRead))).await;
}
#[tokio::test]
async fn missing_bounded_setup_refuses_before_dispatch() {
    Box::pin(run(Scenario::ForkFailure(Failure::Unbounded))).await;
}
#[tokio::test]
async fn missing_registrar_refuses_before_dispatch() {
    Box::pin(run(Scenario::ForkFailure(Failure::NoRegistrar))).await;
}
#[tokio::test]
async fn denied_start_eligibility_refuses_before_dispatch() {
    Box::pin(run(Scenario::ForkFailure(Failure::Admission))).await;
}
#[tokio::test]
async fn no_runtime_never_sends_a_fork() {
    Box::pin(run(Scenario::ForkFailure(Failure::NoRuntime))).await;
}
#[tokio::test]
async fn no_token_store_never_sends_a_fork() {
    Box::pin(run(Scenario::ForkFailure(Failure::NoTokens))).await;
}
#[tokio::test]
async fn token_mint_failure_never_sends_a_fork() {
    Box::pin(run(Scenario::ForkFailure(Failure::Mint))).await;
}
#[tokio::test]
async fn missing_mode_at_launch_never_sends_a_fork() {
    Box::pin(run(Scenario::ForkFailure(Failure::NoMode))).await;
}
#[tokio::test]
async fn changed_link_after_preparation_never_sends_a_fork() {
    Box::pin(run(Scenario::ForkFailure(Failure::ChangedLink))).await;
}
#[tokio::test]
async fn a_local_launch_save_failure_closes_the_copy_and_records_unavailable() {
    Box::pin(run(Scenario::ForkFailure(Failure::LaunchSave))).await;
}
#[tokio::test]
async fn agent_error_records_fork_refused() {
    Box::pin(run(Scenario::ForkFailure(Failure::AgentError))).await;
}
#[tokio::test]
async fn agent_exit_after_request_keeps_the_claim_uncertain() {
    Box::pin(run(Scenario::ForkFailure(Failure::AgentExit))).await;
}
#[tokio::test]
async fn unreadable_fork_success_keeps_the_claim_uncertain_on_repeat() {
    Box::pin(run(Scenario::ForkFailure(Failure::MalformedResult))).await;
}
#[tokio::test]
async fn refused_bounded_mode_closes_the_copy_and_records_refusal() {
    Box::pin(run(Scenario::ForkFailure(Failure::ModeError))).await;
}
#[tokio::test]
async fn transport_loss_during_mode_change_is_uncertain() {
    Box::pin(run(Scenario::ForkFailure(Failure::ModeExit))).await;
}
#[tokio::test]
async fn invalid_child_id_closes_the_copy_and_records_refusal() {
    Box::pin(run(Scenario::ForkFailure(Failure::InvalidId))).await;
}
#[tokio::test]
async fn parent_as_child_is_uncertain_and_never_closes_the_parent() {
    Box::pin(run(Scenario::ForkFailure(Failure::ParentId))).await;
}
#[tokio::test]
async fn empty_child_id_is_uncertain() {
    Box::pin(run(Scenario::ForkFailure(Failure::EmptyId))).await;
}

pub(super) struct FailForkMint {
    custody: HostTokenCustody,
    attempts: AtomicUsize,
}

impl FailForkMint {
    pub(super) fn new(tokens: Arc<SessionMcpTokenRegistry>) -> Self {
        Self {
            custody: HostTokenCustody(tokens),
            attempts: AtomicUsize::new(0),
        }
    }

    pub(super) fn assert_fork_mint_attempted_once(&self) {
        assert_eq!(self.attempts.load(Ordering::Relaxed), 2, "parent and fork");
    }
}

impl SessionMcpTokenCustodyPort for FailForkMint {
    fn mint_for_create(
        &self,
        endpoint: EndpointRef,
        operation: OperationId,
    ) -> Result<(McpSessionAuth, PendingCreateTokenGuard), String> {
        if self.attempts.fetch_add(1, Ordering::Relaxed) == 0 {
            return self.custody.mint_for_create(endpoint, operation);
        }
        Err("fixture refused the fork credential".to_owned())
    }

    fn for_session(&self, target: SessionRef) -> Box<dyn GenerationTokenLeaseGuard> {
        self.custody.for_session(target)
    }

    fn revoke_session(&self, target: &SessionRef) -> bool {
        self.custody.revoke_session(target)
    }

    fn revoke_all(&self) {
        self.custody.revoke_all();
    }
}

pub(super) fn unregistered_peer(path: &Path) -> crate::ExternalProviderLaunch {
    AcpFixtureScript::new()
        .expect_request("init", "initialize", json!({}))
        .respond(
            "init",
            json!({"protocolVersion":1,"agentCapabilities":{"sessionCapabilities":{"fork":{}}}}),
        )
        .expect_terminal_request("unexpected", "session/prompt", json!({}))
        .record_diagnostics(path.with_extension("error"))
        .launch()
}

pub(super) fn script(setup: AcpFixtureScript, failure: Failure, path: &Path) -> AcpFixtureScript {
    let fork = |agent: AcpFixtureScript| {
        agent.expect_recorded_request(
            "fork",
            "session/fork",
            json!({"sessionId":"main-session"}),
            path,
        )
    };
    let close = |agent: AcpFixtureScript, child: &str| {
        agent
            .expect_recorded_request("close", "session/close", json!({"sessionId":child}), path)
            .respond("close", json!({}))
    };
    match failure {
        Failure::LaunchSave => close(
            fork(setup).respond("fork", json!({"sessionId":"child-session"})),
            "child-session",
        ),
        Failure::AgentError => fork(setup).respond_error("fork", -32603),
        Failure::AgentExit => fork(setup).exit(),
        Failure::MalformedResult => fork(setup).respond("fork", json!({"sessionId":42})),
        Failure::ModeError | Failure::ModeExit => {
            let mode = fork(setup).respond("fork",json!({"sessionId":"child-session","modes":{
                "currentModeId":"plan","availableModes":[{"id":"plan","name":"Plan"},{"id":"auto","name":"Auto"}]
            }})).expect_recorded_request("mode","session/set_mode",json!({"sessionId":"child-session","modeId":"auto"}),path);
            if matches!(failure, Failure::ModeExit) {
                mode.exit()
            } else {
                close(mode.respond_error("mode", -32603), "child-session")
            }
        }
        Failure::InvalidId => {
            let invalid = "x".repeat(4097);
            close(
                fork(setup).respond("fork", json!({"sessionId":invalid})),
                &invalid,
            )
        }
        Failure::ParentId => fork(setup)
            .respond("fork", json!({"sessionId":"main-session"}))
            .expect_terminal_request("unexpected", "session/prompt", json!({})),
        Failure::EmptyId => fork(setup).respond("fork", json!({"sessionId":""})),
        _ => setup.expect_terminal_request("unexpected", "session/prompt", json!({})),
    }
}

impl Case<'_> {
    pub(super) fn assert_no_fork_sent(&self) {
        assert!(
            !frames(self.path)
                .iter()
                .any(|v| v["method"] == "session/fork")
        );
        assert!(!self.path.with_extension("error").exists());
    }

    pub(super) async fn assert_fork_refusal(
        &self,
        request: &CommandRequest,
        answer: CommandResponse,
        reason: Reason,
    ) {
        let receipt = self
            .writer
            .receipt(self.key, request.request_id.as_str())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(receipt.state, CommandReceiptState::FailedBeforeEffect);
        assert_eq!(receipt.refusal, Some(reason));
        let expected = if reason == Reason::ForkUnavailable {
            CommandNextMove::NewRequestId
        } else {
            CommandNextMove::Nothing
        };
        let CommandResponse::Answered { ending, .. } = &answer else {
            panic!("missing fork reply")
        };
        assert_eq!(
            *ending,
            Ending::Refused {
                reason,
                next: expected,
                event_number: Some(receipt.latest_event_number),
                expected_sequence: None
            }
        );
        assert_eq!(
            self.service
                .submit_command(self.driver, request.clone())
                .await,
            answer
        );
    }

    pub(super) async fn await_fork_refusal(&self, request: &CommandRequest) {
        use switchboard_session_log::{CommandEvent, SessionLogEventPayload};
        self.wait_for_saved(|row| {
            row.record.request_id == request.request_id.as_str()
                && matches!(
                    row.record.payload,
                    SessionLogEventPayload::Command {
                        command: CommandEvent::Ended { .. }
                    }
                )
        })
        .await;
        let repeat = self
            .service
            .submit_command(self.driver, request.clone())
            .await;
        self.assert_fork_refusal(request, repeat, Reason::ForkUnavailable)
            .await;
    }

    // Exercise supervisor guards that the Host normally screens out earlier.
    async fn check_launch_guard(&mut self, failure: Failure) {
        let mut record = self
            .store
            .lock()
            .await
            .session_record(self.parent)
            .await
            .unwrap()
            .unwrap();
        let slot = self.supervisor.registration_slot();
        let opening = slot
            .get()
            .unwrap()
            .prepare_owner_fork(&record)
            .await
            .unwrap();
        match failure {
            Failure::NoRuntime => {
                record.target.endpoint.endpoint_id = "missing-local".to_owned().try_into().unwrap()
            }
            Failure::NoMode => record.resume.requested_mode = None,
            Failure::ChangedLink => take_down(self.central, self.mac).await,
            _ => panic!("expected a launch guard"),
        }
        let reply = self
            .supervisor
            .fork_provider_session(
                record,
                None,
                Box::new(crate::session_authority_adapters::LaunchRegistration(
                    opening,
                )),
            )
            .await;
        assert!(matches!(reply, ForkReply::NotAsked));
        self.assert_no_fork_sent();
    }

    pub(super) async fn check_fork_failure(&mut self, failure: Failure) {
        match failure {
            Failure::NoRuntime | Failure::NoMode | Failure::ChangedLink => {
                return self.check_launch_guard(failure).await;
            }
            Failure::RecordRead
            | Failure::CompactRecord
            | Failure::Unbounded
            | Failure::LaunchSave => {
                let path = self.path.with_file_name("provider.sqlite");
                let mut db =
                    sqlx::SqliteConnection::connect(&format!("sqlite://{}", path.display()))
                        .await
                        .unwrap();
                if matches!(failure, Failure::LaunchSave) {
                    sqlx::query(
                        "CREATE TRIGGER refuse_child BEFORE INSERT ON provider_session_records
                          WHEN NEW.target_session_id='child-session'
                          BEGIN SELECT RAISE(ABORT, 'fixture cannot save launch'); END",
                    )
                    .execute(&mut db)
                    .await
                    .unwrap();
                } else {
                    let update = match failure {
                        Failure::RecordRead | Failure::CompactRecord => sqlx::query(
                            "UPDATE provider_session_records SET requested_policy_json='{' WHERE target_session_id='main-session'",
                        ),
                        _ => sqlx::query(
                            "UPDATE provider_session_records SET requested_mode=NULL WHERE target_session_id='main-session'",
                        ),
                    };
                    assert_eq!(update.execute(&mut db).await.unwrap().rows_affected(), 1);
                }
                db.close().await.unwrap();
                if matches!(failure, Failure::CompactRecord) {
                    use switchboard_session_command_service::{
                        CommandAgentPort, CommandSender, CompactOutcome,
                    };
                    let (service, endpoint, _) = self.key.hub_session().unwrap();
                    let missing = switchboard_session_log::SessionLogKey::for_hub_session(
                        service,
                        endpoint,
                        "missing-session",
                    );
                    for (key, reason) in [
                        (&missing, Reason::HistoryNotRestored),
                        (self.key, Reason::SessionStateChanged),
                    ] {
                        let turn = self.writer.mint_event_id().as_str().parse().unwrap();
                        let answer = self
                            .adapter
                            .compact_session(key, &turn, CommandSender::LocalOwner)
                            .await;
                        assert_eq!(answer, CompactOutcome::Refused(reason));
                    }
                    assert!(
                        !frames(self.path)
                            .iter()
                            .any(|frame| frame["method"] == "session/prompt")
                    );
                    return;
                }
            }
            Failure::Admission => self.withdraw_workspace().await,
            Failure::ModeError | Failure::ModeExit => {
                // Only a full-access parent makes the copy change its mode.
                self.store
                    .lock()
                    .await
                    .record_session_mode(self.parent, "bypassPermissions", 42)
                    .await
                    .unwrap();
            }
            _ => {}
        }
        let request = (self.command)(Action::ForkSession { cut_item_id: None });
        let answer = self
            .service
            .submit_command(self.driver, request.clone())
            .await;
        match failure {
            Failure::LaunchSave => {
                self.assert_fork_refusal(&request, answer, Reason::ForkUnavailable)
                    .await;
                assert_eq!(frames(self.path).last().unwrap()["method"], "session/close");
                self.assert_hidden().await;
            }
            Failure::AgentError | Failure::ModeError | Failure::InvalidId => {
                self.assert_fork_refusal(&request, answer, Reason::ForkRefused)
                    .await;
                if !matches!(failure, Failure::AgentError) {
                    assert_eq!(frames(self.path).last().unwrap()["method"], "session/close");
                }
            }
            Failure::AgentExit
            | Failure::MalformedResult
            | Failure::ModeExit
            | Failure::ParentId
            | Failure::EmptyId => {
                let receipt = self
                    .writer
                    .receipt(self.key, request.request_id.as_str())
                    .await
                    .unwrap()
                    .unwrap();
                assert_eq!(receipt.state, CommandReceiptState::Claimed);
                assert!(
                    matches!(&answer,CommandResponse::Answered { ending:Ending::MayHaveHappened { event_number },.. } if *event_number==receipt.latest_event_number)
                );
                assert_eq!(
                    self.service.submit_command(self.driver, request).await,
                    answer
                );
            }
            _ => {
                let reason = if matches!(failure, Failure::Admission) {
                    Reason::ForkRefused
                } else {
                    Reason::ForkUnavailable
                };
                self.assert_fork_refusal(&request, answer, reason).await;
                self.assert_no_fork_sent();
                return;
            }
        }
        assert_eq!(
            frames(self.path)
                .iter()
                .filter(|frame| frame["method"] == "session/fork")
                .count(),
            1
        );
    }
}
