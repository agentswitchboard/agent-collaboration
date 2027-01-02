use super::{clock, id, launch};
use approval_request_protocol::*;
use claude_sdk_harness::{
    ClaudeSdkApprovalAttachment, ClaudeSdkApprovalHarness, ClaudeSdkProvider,
    provider_binding::ProviderConfig,
};
use provider_session_machines::harness_lifecycle::{SessionHarnessPayloads, SessionLifecycleFact};
use serde_json::json;
use session_event_model::ProviderAuthStatus;
use std::sync::Arc;
use switchboard_approval_ports::*;
use switchboard_harness_contracts::*;
use tokio::sync::{mpsc, oneshot};
use tokio_util::task::TaskTracker;
use uuid::Uuid;

struct Custody(mpsc::UnboundedSender<ApprovalAsk>);
impl ApprovalCustodyPort for Custody {
    fn admit_ask(&self, a: ApprovalAsk) {
        self.0.send(a).unwrap()
    }
    fn wait_ended(&self, _: MacWaitEnded) {}
    fn reply_handle_unavailable(&self, _: ReplyHandleUnavailable) {}
}
struct Receiver(mpsc::UnboundedSender<SessionLifecycleFact>);
impl EventPort<SessionLifecycleFact> for Receiver {
    fn send<'a>(&'a self, event: SessionLifecycleFact) -> EventSendFuture<'a>
    where
        SessionLifecycleFact: 'a,
    {
        Box::pin(async move { self.0.send(event).map_err(|_| EventRefusal::Stopped) })
    }
}
impl HarnessOwnerEvents<ProviderAuthStatus> for Receiver {
    fn report_connection_auth(&self, _: ProviderAuthStatus) -> CallbackAdmission {
        CallbackAdmission::Admitted
    }
    fn report_harness_gone(&self) -> EventSendFuture<'_> {
        Box::pin(async { Ok(()) })
    }
}
struct Completion<T>(oneshot::Sender<T>);
impl<T: Send> ReservedReply<T> for Completion<T> {
    fn send(self: Box<Self>, reply: T) {
        let _ = self.0.send(reply);
    }
}
fn channel<T: Send + 'static>() -> (LifecycleReply<T>, oneshot::Receiver<T>) {
    let (tx, rx) = oneshot::channel();
    (Box::new(Completion(tx)), rx)
}
fn live() -> RunRetirement {
    Box::pin(std::future::pending())
}
struct Fixture {
    binding: Box<dyn OwnerHarnessBinding<SessionHarnessPayloads<LocalSessionBindingId>>>,
    owner: OwnerAddress,
    run: RunAttempt<LoadAttempt>,
    events: Arc<Receiver>,
    facts: mpsc::UnboundedReceiver<SessionLifecycleFact>,
    asks: mpsc::UnboundedReceiver<ApprovalAsk>,
    harness: Arc<ClaudeSdkApprovalHarness>,
    answers: CustodyApprovalValues,
    local: LocalSessionBindingId,
    tasks: TaskTracker,
}
impl Fixture {
    fn new() -> Self {
        Self::with_elevation_policy(|_| false)
    }
    fn with_elevation_policy(authorize: fn(&DispatchAuthorization) -> bool) -> Self {
        let (values, answers, owner_values) = approval_value_builders();
        let harness = Arc::new(ClaudeSdkApprovalHarness::new(values));
        let (tx, asks) = mpsc::unbounded_channel();
        let approvals = ClaudeSdkApprovalAttachment {
            harness: harness.clone(),
            custody: Arc::new(Custody(tx)),
            router_tools: [("router".into(), "inspect".into())].into(),
        };
        let tasks = TaskTracker::new();
        let provider = ClaudeSdkProvider::new(
            ProviderConfig {
                launch: launch(),
                clock: clock(),
                approvals: Arc::new(move || Some(approvals.clone())),
                retirement: tokio_util::sync::CancellationToken::new(),
                tasks: tasks.clone(),
                setup: Arc::new(|_| json!({})),
                authorize_full_access: Arc::new(|_| false),
                authorize_elevation: Arc::new(authorize),
            },
            Arc::new(|c: &LocalSessionBindingId| Some(c.clone())),
        );
        let owner = OwnerAddress {
            incarnation: OwnerIncarnation(Uuid::now_v7()),
            connection_epoch: ConnectionEpoch(Uuid::now_v7()),
        };
        let (tx, facts) = mpsc::unbounded_channel();
        let events = Arc::new(Receiver(tx));
        let binding = provider.bind(owner, events.clone());
        let run = RunAttempt {
            generation: SessionGeneration::from_number(1),
            attempt: LoadAttempt(Uuid::now_v7()),
        };
        Self {
            binding,
            owner,
            run,
            events,
            facts,
            asks,
            harness,
            answers,
            local: owner_values.allocate_session_binding(id().parse().unwrap()),
            tasks,
        }
    }
    async fn open(&mut self, cwd: &str) -> OpeningFact {
        self.restore(cwd, false).await
    }
    async fn restore(&mut self, cwd: &str, recreate_if_empty: bool) -> OpeningFact {
        let (reply, response) = channel();
        let request = OpenRequest::Restore {
            recreate_if_empty,
            owner: self.owner,
            run: self.run,
            session: HarnessSessionId(id()),
            via: RestoreVia::Load,
            setup: OpenSetup {
                cwd: cwd.into(),
                requested_access: None,
                work_roots: Default::default(),
                scratch_folder: None,
                mcp_session_auth: None,
            },
            requested_mode: None,
            requested_model: None,
            requested_effort: None,
        };
        self.binding
            .open(request, reply, self.events.clone(), live())
            .unwrap();
        response.await.unwrap()
    }
    async fn activate(&mut self) {
        self.activate_at("/work").await;
    }
    async fn activate_at(&mut self, cwd: &str) {
        let OpeningFact::Restored {
            opening: RestoredOpening::Loaded { readback, .. },
            ..
        } = self.open(cwd).await
        else {
            panic!("restore failed")
        };
        assert!(
            matches!(self.facts.recv().await,Some(SessionLifecycleFact::Replay{history,..}) if !history.is_empty())
        );
        let accepted = AcceptedRunSettings {
            catalogue: readback.catalogue,
            router_auto_requested: false,
        };
        self.binding
            .accept_settings(OpenAttempt::Restore(self.run), &accepted, &[])
            .unwrap();
        self.binding
            .activate(
                ActivationSetup::Restored(self.run),
                accepted,
                self.events.clone(),
                live(),
            )
            .unwrap();
    }
    fn prompt(&mut self, text: &str) -> (oneshot::Receiver<WorkReply>, Box<dyn ApprovalLease>) {
        self.prompt_blocks(&[PromptContent::text(text.into()).unwrap()])
    }
    fn prompt_blocks(
        &mut self,
        blocks: &[PromptContent],
    ) -> (oneshot::Receiver<WorkReply>, Box<dyn ApprovalLease>) {
        let turn = TurnId(Uuid::now_v7());
        let run = self.run.generation;
        let key = DispatchAuthorization {
            incarnation: self.owner.incarnation,
            run,
            input_id: InputId::generate(),
            authorization_seq: 1,
            target: AuthorizationTarget::NewTurn,
        };
        self.binding
            .set_scope(TurnMembership::Provisional { run, turn });
        let lease = self
            .binding
            .install_approval_lease_before_offer(
                ExactTurn {
                    turn,
                    run: TransportRun {
                        incarnation: self.owner.incarnation,
                        generation: run,
                    },
                },
                self.local.clone(),
            )
            .unwrap();
        let (reply, result) = channel();
        self.binding
            .offer_prompt(key.clone(), turn, HarnessContent::Input(blocks), reply)
            .unwrap();
        assert_eq!(
            self.binding.hand_over(&key, &mut || true).unwrap(),
            DispatchResult::Taken(key)
        );
        (result, lease)
    }
    async fn stop(self) {
        self.binding.retire(self.run.generation);
        self.tasks.close();
        self.tasks.wait().await
    }
}
#[tokio::test]
async fn pre_open_failure_is_a_refusal() {
    for (path, reason) in [
        ("/unsafe", "full access requires owner approval"),
        ("/early", "full access requires owner approval"),
        ("/policy-failed", "Claude settings could not be loaded"),
        ("/settings-threw", "Claude settings could not be loaded"),
    ] {
        let mut f = Fixture::new();
        let OpeningFact::RestoreFailed {
            failure:
                OpeningFailure::Refused(ProviderWireFailure {
                    kind: ProviderWireFailureKind::Recognized { explanation },
                    ..
                }),
            ..
        } = f.open(path).await
        else {
            panic!("unclassified opening failure for {path}")
        };
        assert!(explanation.contains(reason), "{path}: {explanation}");
        f.stop().await;
    }
}

#[tokio::test]
async fn opening_classifies_missing_transcripts_and_sign_in_errors() {
    for (path, expected, code) in [
        (
            "/missing-session",
            ProviderWireFailureKind::SessionNotFound,
            -32004,
        ),
        (
            "/auth-failure",
            ProviderWireFailureKind::AuthenticationRequired,
            -32001,
        ),
    ] {
        let mut fixture = Fixture::new();
        let OpeningFact::RestoreFailed {
            failure: OpeningFailure::Refused(failure),
            ..
        } = fixture.open(path).await
        else {
            panic!("expected a definite refusal for {path}")
        };
        assert_eq!(failure.kind, expected);
        assert_eq!(failure.code, code);
        assert!(failure.definitely_no_effect());
        fixture.stop().await;
    }
}

#[tokio::test]
async fn creating_with_unapproved_full_access_names_the_required_approval() {
    let mut fixture = Fixture::new();
    let (reply, result) = channel();
    fixture
        .binding
        .open(
            OpenRequest::Create {
                owner: fixture.owner,
                attempt: CreateAttempt(Uuid::now_v7()),
                registration: CreateRegistration::Standalone,
                setup: OpenSetup {
                    cwd: "/work".into(),
                    requested_access: None,
                    work_roots: Default::default(),
                    scratch_folder: None,
                    mcp_session_auth: None,
                },
                requested: RequestedProviderSettings {
                    mode: Some("bypassPermissions".into()),
                    ..Default::default()
                },
            },
            reply,
            fixture.events.clone(),
            live(),
        )
        .unwrap();
    let OpeningFact::CreateFailed {
        remote: CreationEffect::None,
        failure:
            OpeningFailure::Refused(ProviderWireFailure {
                kind: ProviderWireFailureKind::Recognized { explanation },
                code: -32001,
                ..
            }),
        ..
    } = result.await.unwrap()
    else {
        panic!("expected full access refusal without remote effect")
    };
    assert!(explanation.contains("full access requires owner approval"));
    fixture.stop().await;
}
#[tokio::test]
async fn post_activation_compromise_never_confirms_no_effect() {
    for text in ["unsafe-status", "unsafe-init"] {
        let mut f = Fixture::new();
        f.activate().await;
        let (result, _lease) = f.prompt(text);
        let WorkReply::Dispatch(DispatchResult::PromptFailed { failure, .. }) =
            result.await.unwrap()
        else {
            panic!("expected rejection")
        };
        assert_eq!(failure.code, -32001);
        assert!(!failure.definitely_no_effect());
        loop {
            if let SessionLifecycleFact::RunObservationFailed { run } =
                f.facts.recv().await.unwrap()
            {
                assert_eq!(run, f.run.generation);
                break;
            }
        }
        f.stop().await;
    }
}
#[tokio::test]
async fn approval_and_question_submit_once_through_custody() {
    for text in ["ask", "question"] {
        let mut f = Fixture::new();
        f.activate().await;
        let (result, _lease) = f.prompt(text);
        let ask = f.asks.recv().await.unwrap();
        let by = DecidedBy::Person {
            person_id: id().parse().unwrap(),
        };
        let answer = OfferedOptionId::new(1).unwrap();
        let ending = if text == "ask" {
            assert!(matches!(ask.offer(), ProviderAskOffer::ToolRequest { .. }));
            PrivateEnding::ProviderApproval {
                ending: HolderEnding::Decided { answer, by },
            }
        } else {
            assert!(matches!(
                ask.offer(),
                ProviderAskOffer::ProviderQuestion { .. }
            ));
            let answer = QuestionAnswer::answered(vec![QuestionFieldAnswer {
                field_id: QuestionFieldId::new(1).unwrap(),
                value: QuestionAnswerValue::SelectedOptions {
                    selected_option_ids: vec![answer],
                },
            }])
            .unwrap();
            PrivateEnding::ProviderQuestion {
                ending: HolderEnding::Decided { answer, by },
            }
        };
        let submit = || {
            f.answers.started_reply_submission(
                ask.waiting_request().clone(),
                f.answers.central_reply_kind(ending.clone()),
            )
        };
        assert_eq!(
            f.harness.submit_started_reply(submit()).kind(),
            ReplySubmissionKind::Handover(ReplyHandoverKind::HandedToConnection)
        );
        assert_eq!(
            f.harness.submit_started_reply(submit()).kind(),
            ReplySubmissionKind::SlotGoneBeforeSubmission
        );
        let WorkReply::Dispatch(DispatchResult::PromptFinished {
            outcome: WireOutcome::Confirmed(done),
            ..
        }) = result.await.unwrap()
        else {
            panic!("expected reply")
        };
        assert!(
            done.response
                .contains(if text == "ask" { "echo hello" } else { "Blue" })
        );
        f.stop().await;
    }
}

#[tokio::test]
async fn created_session_uses_held_settings_and_reports_plan_model_drift() {
    let mut f = Fixture::new();
    let attempt = CreateAttempt(Uuid::now_v7());
    let (reply, result) = channel();
    f.binding
        .open(
            OpenRequest::Create {
                owner: f.owner,
                attempt,
                registration: CreateRegistration::Standalone,
                setup: OpenSetup {
                    cwd: "/work".into(),
                    requested_access: None,
                    work_roots: Default::default(),
                    scratch_folder: None,
                    mcp_session_auth: None,
                },
                requested: RequestedProviderSettings {
                    mode: Some("plan".into()),
                    model: Some("haiku".into()),
                    ..Default::default()
                },
            },
            reply,
            f.events.clone(),
            live(),
        )
        .unwrap();
    assert!(matches!(result.await.unwrap(),OpeningFact::Created{attempt:a,..} if a==attempt));
    let (reply, result) = channel();
    f.binding.configure_created(attempt, reply, live()).unwrap();
    let CreatedSetupFact::Configured { report, .. } = result.await.unwrap() else {
        panic!("unconfigured")
    };
    assert_eq!(
        report.effective_settings.model.as_deref(),
        Some("claude-sonnet-5-6")
    );
    let accepted = AcceptedRunSettings {
        catalogue: report.catalogue,
        router_auto_requested: false,
    };
    f.binding
        .accept_settings(OpenAttempt::Create(attempt), &accepted, &[])
        .unwrap();
    let generation = f.run.generation;
    f.binding
        .activate(
            ActivationSetup::Created {
                attempt,
                generation,
            },
            accepted,
            f.events.clone(),
            live(),
        )
        .unwrap();
    let (reply, _lease) = f.prompt("drift");
    assert!(matches!(
        reply.await.unwrap(),
        WorkReply::Dispatch(DispatchResult::PromptFinished {
            outcome: WireOutcome::Confirmed(_),
            ..
        })
    ));
    let mut changed = false;
    while let Ok(event) = f.facts.try_recv() {
        if let SessionLifecycleFact::StreamFlush { observations, .. } = event {
            changed|=observations.iter().any(|o|matches!(o,SessionObservation::Event(session_event_model::SessionEvent::SettingsChanged{settings}) if settings.model.as_deref()==Some("claude-sonnet-5-6")&&settings.mode.as_deref()==Some("plan")));
        }
    }
    assert!(changed);
    let (reply, result) = channel();
    f.binding
        .close(
            RunAttempt {
                generation,
                attempt: CloseAttempt(Uuid::now_v7()),
            },
            reply,
        )
        .unwrap();
    assert!(matches!(result.await.unwrap(), CloseFact::Closed { .. }));
    f.stop().await;
}

#[tokio::test]
async fn interrupt_waits_for_the_exact_approval_responder_to_drain() {
    let mut fixture = Fixture::new();
    fixture.activate().await;
    let (result, _lease) = fixture.prompt("ask");
    let ask = fixture.asks.recv().await.unwrap();
    let key = DispatchAuthorization {
        incarnation: fixture.owner.incarnation,
        run: fixture.run.generation,
        input_id: InputId::generate(),
        authorization_seq: 2,
        target: AuthorizationTarget::ExistingTurn {
            turn: TurnId(ask.scope().turn_id().as_str().parse().unwrap()),
        },
    };
    let (reply, mut completed) = channel();
    let mut slot = Some(reply);
    assert_eq!(
        fixture.binding.begin_cancel(
            key.clone(),
            &mut || ReplyAdmission::Reserved(slot.take().unwrap()),
            live()
        ),
        CancelDrainStart::Waiting
    );
    assert!(matches!(
        completed.try_recv(),
        Err(oneshot::error::TryRecvError::Empty)
    ));
    let release = fixture
        .answers
        .release_unstarted_wait(ask.waiting_request().clone());
    assert_eq!(
        fixture.harness.release_unstarted_wait(release).kind(),
        WaitReleaseKind::ReleasedWithoutReply
    );
    assert_eq!(
        completed.await.unwrap(),
        WorkReply::Dispatch(DispatchResult::CancelDrainFinished(key.clone()))
    );
    assert_eq!(
        fixture
            .binding
            .send_cancel(key.clone(), CancelDrainWait::Drained),
        DispatchResult::CancelTaken {
            authorization: key,
            drain: CancelDrainReport::Drained
        }
    );
    let WorkReply::Dispatch(DispatchResult::PromptFinished {
        outcome: WireOutcome::Confirmed(done),
        ..
    }) = result.await.unwrap()
    else {
        panic!("missing prompt settlement")
    };
    assert!(done.response.contains("deny"));
    fixture.stop().await;
}

#[tokio::test]
async fn only_the_injected_server_gets_catalogue_allowance() {
    for text in ["router", "external"] {
        let mut fixture = Fixture::new();
        fixture.activate().await;
        let (mut result, _lease) = fixture.prompt(text);
        tokio::select! {
            answer = &mut result => {
                assert_eq!(text, "router");
                let WorkReply::Dispatch(DispatchResult::PromptFinished{outcome:WireOutcome::Confirmed(done),..})=answer.unwrap()else{panic!("missing router reply")};
                assert!(done.response.contains("allow"));
            }
            ask = fixture.asks.recv() => {
                assert_eq!(text, "external");
                assert!(ask.is_some());
            }
        }
        fixture.stop().await;
    }
}

#[path = "restore_window.rs"]
mod restore_window;

#[path = "attachments.rs"]
mod attachments;

#[tokio::test]
async fn missing_transcript_requires_explicit_recreation_permission() {
    for allowed in [false, true] {
        let mut fixture = Fixture::new();
        let fact = fixture.restore("/empty-restore", allowed).await;
        if allowed {
            assert!(matches!(fact, OpeningFact::Restored { run, .. } if run == fixture.run));
            assert!(
                matches!(fixture.facts.recv().await, Some(SessionLifecycleFact::Replay { history, .. }) if history.is_empty())
            );
        } else {
            assert!(matches!(
                fact,
                OpeningFact::RestoreFailed {
                    failure: OpeningFailure::Refused(ProviderWireFailure {
                        kind: ProviderWireFailureKind::SessionNotFound,
                        ..
                    }),
                    ..
                }
            ));
        }
        fixture.stop().await;
    }
}
