//! Real Host composition, session owner, SQLite store, approval custody and Node
//! bridge. Only the Claude CLI, SDK and account credentials are local fixtures.
use super::{ExternalProviderSupervisor, harness_connection::HostApprovalAttachment};
use crate::{
    ExternalProviderLaunchBinding, ExternalProviderStartup, ProviderSessionAccountPinStore,
    ProviderSessionActivity, compose_approval_core,
    provider_startup_composition::{compose_provider_startup, resolve_account_cli_paths},
};
use collaboration_contracts::ProviderConversationBackend;
use collaboration_protocol::{
    ConversationCreateRequest, ConversationLoadRequest, ConversationOperationFailure,
    ConversationOperationFailureKind, ConversationOperationSettlement as Settlement,
    ConversationOperationWaitOutput, ConversationOperationWaitRequest, ConversationPromptRequest,
    EndpointAvailability, MessageContent, MessageDelivery, OperationId, ProviderBindingIdentity,
    ProviderIdentity, ProviderRequestedPolicy, ProviderRequestedSettings, ProviderSettingName,
    ProviderSettingsSetRequest, ProviderTransport, RouterAccess, SessionRef,
};
use collaboration_runtime::new_service_uuid;
use serde_json::json;
use std::{fs, os::unix::fs::PermissionsExt, path::Path, sync::Arc};
use switchboard_account_contracts::{
    AccountHarnessKind, AccountProfile, AccountProfileId, AccountProfileStorePort, CredentialClass,
    CreditUsagePolicy, PrincipalSlotId, ProfileAdminStatus, ProfileHomeKind,
};
use switchboard_approval_ports::{
    ApprovalAsk, ApprovalCustodyPort, MacWaitEnded, ProviderAskOffer, ReplyHandleUnavailable,
};
use switchboard_session_events::{
    ProviderSessionEventHub, SessionLogWriter, TypedItemChange, TypedItemsAttachment,
};
use switchboard_session_payloads::{
    AssistantBody, ItemBody, ToolAction, ToolState,
    side_question::{SideQuestionAction, SideQuestionReply},
};
use switchboard_session_store::ProviderOperationStore;
use switchboard_session_store_contracts::{ProviderSessionRecord, ProviderSessionResumeInputs};
use tokio::sync::{Mutex, broadcast::error::RecvError, mpsc};

// Observe the boundary without replacing custody's decision or reply route.
struct ObserveAsks {
    core: Arc<dyn ApprovalCustodyPort + Send + Sync>,
    seen: mpsc::UnboundedSender<ProviderAskOffer>,
}
impl ApprovalCustodyPort for ObserveAsks {
    fn admit_ask(&self, ask: ApprovalAsk) {
        self.seen.send(ask.offer().clone()).unwrap();
        self.core.admit_ask(ask);
    }
    fn wait_ended(&self, event: MacWaitEnded) {
        self.core.wait_ended(event);
    }
    fn reply_handle_unavailable(&self, event: ReplyHandleUnavailable) {
        self.core.reply_handle_unavailable(event);
    }
}

pub(super) fn sdk_package(root: &Path) -> ExternalProviderLaunchBinding {
    let module = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../providers/claude-sdk/fake-sdk.ts")
        .canonicalize()
        .unwrap();
    let sdk = root.join("sdk.mjs");
    fs::write(
        root.join("package.json"),
        json!({"name":"@anthropic-ai/claude-agent-sdk","version":"0.3.341"}).to_string(),
    )
    .unwrap();
    fs::write(&sdk, format!("export * from {};", json!(module))).unwrap();
    let mut binding = ExternalProviderLaunchBinding::claude(
        node_test_fixture::node_executable().unwrap(),
        Vec::new(),
    )
    .unwrap();
    binding.launch.environment.push((
        "SWITCHBOARD_CLAUDE_SDK_PATH".into(),
        sdk.to_str().unwrap().to_owned(),
    ));
    codex_router_test_support::global_claude_fixture::declare_signed_in_claude_fixture(
        root,
        &mut binding.launch.environment,
    )
    .unwrap();
    binding
}

fn policy() -> ProviderRequestedPolicy {
    ProviderRequestedPolicy {
        access: RouterAccess::WorkspaceWrite,
    }
}

struct Host {
    directory: collaboration_runtime::EndpointDirectory,
    root: tempfile::TempDir,
    supervisor: Arc<ExternalProviderSupervisor>,
    hub: Arc<ProviderSessionEventHub>,
    store: Arc<Mutex<ProviderOperationStore>>,
    binding: ProviderBindingIdentity,
    asks: mpsc::UnboundedReceiver<ProviderAskOffer>,
    actor: ProviderIdentity,
}

impl Host {
    async fn start(managed: bool) -> Self {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().canonicalize().unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        let clock = crate::external_provider_runtime::acp_scripted_fixture::manual_clock();
        let identity = new_service_uuid().unwrap();
        let store = Arc::new(Mutex::new(
            ProviderOperationStore::open(&path.join("sessions.sqlite"))
                .await
                .unwrap(),
        ));
        let mut providers = vec![ExternalProviderStartup::Launch(Box::new(sdk_package(
            &path,
        )))];
        let (accounts, owner) = if managed {
            let pins = ProviderSessionAccountPinStore::new(
                store.clone(),
                identity.clone(),
                String::from(identity.clone()).parse().unwrap(),
            );
            let accounts = crate::harness_accounts_composition::compose_host_accounts(
                &path,
                &path.join("codex"),
                clock.clone(),
                pins,
                Arc::default(),
                resolve_account_cli_paths(&mut providers).unwrap(),
            )
            .await
            .unwrap();
            let owner: workspace_ids::PersonId = String::from(AccountProfileId::new_v7(1, [2; 10]))
                .parse()
                .unwrap();
            accounts
                .controller()
                .store()
                .save_profile(&AccountProfile {
                    profile_id: AccountProfileId::new_v7(1, [1; 10]),
                    label: "managed".to_owned().try_into().unwrap(),
                    harness: AccountHarnessKind::Claude,
                    home: ProfileHomeKind::ManagedIsolated,
                    credential: CredentialClass::Personal {
                        owner_person_id: owner.clone(),
                    },
                    admin_status: ProfileAdminStatus::Enabled,
                    credit_usage_policy: CreditUsagePolicy::Disallow,
                    weekly_quota_floor_bps: None,
                    principal_slot_id: Some(PrincipalSlotId::new_v7(1, [3; 10])),
                    created_at_ms: 1,
                    updated_at_ms: 1,
                })
                .await
                .unwrap();
            (Some(accounts), Some(owner))
        } else {
            (None, None)
        };
        let log = SessionLogWriter::open_running_for_test(
            &path.join(switchboard_session_events::SESSION_LOG_FILE_NAME),
            clock.clone(),
        )
        .await
        .unwrap();
        let startup = compose_provider_startup(
            None,
            providers,
            accounts,
            owner,
            log.clone(),
            Some(store.clone()),
            &identity,
            &identity,
            &[],
            None,
            Arc::new(collaboration_service::SessionMcpTokenRegistry::new()),
            clock.clone(),
        )
        .await
        .unwrap();
        let endpoint = startup.endpoints.first().unwrap();
        assert!(
            matches!(
                endpoint.availability,
                EndpointAvailability::Available { .. }
            ),
            "{:?}",
            endpoint.availability
        );
        let directory = collaboration_runtime::EndpointDirectory::new(identity.clone());
        directory.publish(endpoint.clone()).unwrap();
        let supervisor = startup.supervisor.unwrap();
        let binding = supervisor.binding(&endpoint.endpoint).unwrap();
        assert_eq!(binding.transport, ProviderTransport::LocalProtocol);
        if managed {
            assert!(
                supervisor
                    .pool_for_test(&endpoint.endpoint)
                    .is_some_and(|pool| pool.claude().is_some())
            );
        }
        let core = compose_approval_core(
            clock,
            supervisor.approval_session_record(),
            log,
            crate::ApprovalLogEffects::default(),
        );
        let (seen, asks) = mpsc::unbounded_channel();
        let mut sdk = core.claude_sdk_attachment;
        sdk.custody = Arc::new(ObserveAsks {
            core: sdk.custody,
            seen,
        });
        supervisor.attach_approval_custody(
            HostApprovalAttachment {
                acp: core.acp_attachment,
                codex: Some(core.codex_harness),
                claude_sdk: Some(sdk),
            },
            core.session_binding_port,
            core.owner_values,
        );
        let mut actor = super::tests::requester();
        actor.endpoint.service_id = identity;
        Self {
            directory,
            root,
            supervisor,
            hub: startup.hub.unwrap(),
            store,
            binding,
            asks,
            actor: actor.into(),
        }
    }

    async fn settle(
        &self,
        operation_id: OperationId,
    ) -> Result<Settlement, Box<ConversationOperationFailure>> {
        let result = self
            .supervisor
            .wait(ConversationOperationWaitRequest {
                operation_id,
                timeout_seconds: 30.try_into().unwrap(),
            })
            .await?;
        let ConversationOperationWaitOutput::Available { settlement } = result.output else {
            panic!("no retained settlement")
        };
        Ok(settlement)
    }

    async fn create(&self) -> SessionRef {
        let operation_id = OperationId::generate();
        self.supervisor
            .create_unregistered_for_test(ConversationCreateRequest {
                session_kind: None,
                operation_id: operation_id.clone(),
                endpoint: self.binding.endpoint.clone(),
                generation: None,
                working_directory: self.root.path().display().to_string().try_into().unwrap(),
                created_by: self.actor.clone(),
                approver: self.actor.clone(),
                requested_policy: policy(),
                settings: Some(ProviderRequestedSettings {
                    mode: Some("plan".to_string()),
                    model: Some("haiku".to_string()),
                    ..Default::default()
                }),
                work_roots: vec![],
                target_machine_id: None,
                full_access_approval_id: None,
            })
            .await
            .unwrap();
        let Settlement::Created {
            target,
            effective_settings,
        } = self.settle(operation_id).await.unwrap()
        else {
            panic!("create did not apply settings")
        };
        assert_eq!(effective_settings.mode.as_deref(), Some("plan"));
        assert_eq!(
            effective_settings.model.as_deref(),
            Some("claude-sonnet-5-6")
        );
        target
    }

    async fn submit(
        &self,
        target: &SessionRef,
        text: &str,
        delivery: MessageDelivery,
    ) -> Result<OperationId, Box<ConversationOperationFailure>> {
        let operation_id = OperationId::generate();
        self.supervisor
            .prompt(ConversationPromptRequest {
                operation_id: operation_id.clone(),
                target: target.clone(),
                generation: Some(self.binding.generation.clone()),
                requested_by: self.actor.clone(),
                approver: self.actor.clone(),
                delivery,
                input_id: None,
                prompt: MessageContent::HumanUser {
                    text: text.to_owned().try_into().unwrap(),
                },
            })
            .await?;
        Ok(operation_id)
    }

    async fn wait_for_typed_item(
        &self,
        board: &message_board::SessionRef,
        mut items: TypedItemsAttachment,
        predicate: impl Fn(&ItemBody) -> bool,
    ) {
        loop {
            // A rebase replaces the sender. Its successor may already hold the item.
            if items
                .snapshot
                .items
                .iter()
                .any(|item| predicate(&item.body))
            {
                return;
            }
            loop {
                match items.receiver.recv().await {
                    Ok(TypedItemChange::Placed(item) | TypedItemChange::Updated(item)) => {
                        if predicate(&item.body) {
                            return;
                        }
                    }
                    Ok(TypedItemChange::Completed(_)) => {}
                    Ok(TypedItemChange::Reset { .. })
                    | Err(RecvError::Closed | RecvError::Lagged(_)) => break,
                }
            }
            items = self
                .hub
                .follow_typed_items_live(board.clone())
                .await
                .unwrap();
        }
    }

    async fn submit_held_prompt(&self, target: &SessionRef) -> OperationId {
        let board = ProviderIdentity::session_to_board(target).unwrap();
        let items = self
            .hub
            .follow_typed_items_live(board.clone())
            .await
            .unwrap();
        let held = self
            .submit(target, "hold", MessageDelivery::Auto)
            .await
            .unwrap();
        self.wait_for_typed_item(&board, items, |body| {
            matches!(body, ItemBody::Assistant {
                body: AssistantBody::Message { text }, ..
            } if text.text() == "part")
        })
        .await;
        held
    }

    async fn completed(&self, id: OperationId) -> String {
        let Settlement::PromptCompleted {
            response: Some(text),
            ..
        } = self.settle(id).await.unwrap()
        else {
            panic!("no prompt response")
        };
        text.into()
    }

    async fn load(
        &self,
        mode: Option<&str>,
    ) -> Result<Settlement, Box<ConversationOperationFailure>> {
        let target = SessionRef {
            endpoint: self.binding.endpoint.clone(),
            session_id: uuid::Uuid::now_v7().to_string().try_into().unwrap(),
        };
        let record = ProviderSessionRecord {
            target: target.clone(),
            desired_state: Default::default(),
            antigravity_account_id: None,
            working_directory: "/unsafe".to_owned().try_into().unwrap(),
            requested_policy: policy(),
            created_by: self.actor.clone(),
            approver: self.actor.clone(),
            updated_at_ms: 1,
            resume: ProviderSessionResumeInputs {
                requested_mode: mode.map(str::to_owned),
                requested_model: Some("sonnet".to_owned()),
                requested_effort: Some("low".to_owned()),
                ..Default::default()
            },
        };
        self.store
            .lock()
            .await
            .record_session(&record)
            .await
            .unwrap();
        let operation_id = OperationId::generate();
        self.supervisor
            .load(ConversationLoadRequest {
                operation_id: operation_id.clone(),
                target,
                generation: None,
                working_directory: record.working_directory,
                requested_by: self.actor.clone(),
                approver: self.actor.clone(),
                requested_policy: policy(),
            })
            .await?;
        self.settle(operation_id).await
    }
}

#[tokio::test]
async fn managed_profile_starts_native_session_and_publishes_typed_tool_output_and_model_drift() {
    let host = Host::start(true).await;
    let target = host.create().await;
    let board = ProviderIdentity::session_to_board(&target).unwrap();
    let items = host
        .hub
        .follow_typed_items_live(board.clone())
        .await
        .unwrap();
    let op = host
        .submit(&target, "drift", MessageDelivery::Auto)
        .await
        .unwrap();
    assert_eq!(host.completed(op).await, "done");
    host.wait_for_typed_item(&board, items, |body| {
        if let ItemBody::Assistant {
            body: AssistantBody::ToolCall { call },
            ..
        } = body
            && let ToolState::Completed {
                output: Some(output),
                ..
            } = &call.state
        {
            assert!(
                matches!(&call.action,ToolAction::Shell{command,..} if command.text()=="echo hi")
            );
            assert!(output.text().contains("hi"));
            return true;
        }
        false
    })
    .await;
    let snapshot = host.supervisor.owner_session_snapshot(&target).unwrap();
    let effective = snapshot.settings_catalogue.unwrap().effective_settings();
    assert_eq!(effective.mode.as_deref(), Some("plan"));
    assert_eq!(effective.model.as_deref(), Some("claude-sonnet-5-6"));
    host.supervisor.shutdown().await.unwrap();
}

#[tokio::test]
async fn only_a_running_turn_accepts_steer_and_queue_runs_after_idle() {
    let host = Host::start(false).await;
    let target = host.create().await;
    let refused = match host
        .submit(&target, "too early", MessageDelivery::Steer)
        .await
    {
        Err(err) => err,
        Ok(id) => host.settle(id).await.unwrap_err(),
    };
    assert_eq!(refused.kind, ConversationOperationFailureKind::NoActiveTurn);
    let hold = host.submit_held_prompt(&target).await;
    let queued = host
        .submit(&target, "queued", MessageDelivery::Queue)
        .await
        .unwrap();
    let steer = host
        .submit(&target, "now", MessageDelivery::Steer)
        .await
        .unwrap();
    assert!(matches!(
        host.settle(steer).await.unwrap(),
        Settlement::Steered { .. }
    ));
    assert_eq!(host.completed(hold).await, "done");
    assert_eq!(host.completed(queued).await, "done");
    assert_eq!(
        host.supervisor.owner_session_activity(&target),
        ProviderSessionActivity::Idle
    );
    host.supervisor.shutdown().await.unwrap();
}

#[tokio::test]
async fn idle_without_a_result_releases_running_state_without_claiming_success() {
    let host = Host::start(false).await;
    let target = host.create().await;
    let mut snapshots = host
        .supervisor
        .session_owner_for(&target)
        .unwrap()
        .snapshots();
    let operation = host
        .submit(&target, "orphan", MessageDelivery::Auto)
        .await
        .unwrap();
    let failure = host.settle(operation).await.unwrap_err();
    assert_eq!(
        failure.kind,
        ConversationOperationFailureKind::OutcomeUnknown
    );
    assert_eq!(
        failure.effect,
        collaboration_protocol::ProviderOperationEffect::Unknown
    );
    snapshots
        .wait_for(|snapshot| {
            snapshot.activity() == ProviderSessionActivity::Idle
                && snapshot.last_live_turn.is_some()
        })
        .await
        .unwrap();
    host.supervisor.shutdown().await.unwrap();
}

#[tokio::test]
async fn unregistered_tool_and_question_are_denied_by_composed_approval_custody() {
    let mut host = Host::start(false).await;
    let target = host.create().await;
    for text in ["ask", "question"] {
        let op = host
            .submit(&target, text, MessageDelivery::Auto)
            .await
            .unwrap();
        let result = host.completed(op).await;
        let offer = host
            .asks
            .try_recv()
            .expect("the SDK must enter the composed custody port");
        assert!(matches!(
            (text, offer),
            ("ask", ProviderAskOffer::ToolRequest { .. })
                | ("question", ProviderAskOffer::ProviderQuestion { .. })
        ));
        let decision: serde_json::Value = serde_json::from_str(&result).unwrap();
        assert_eq!(decision["behavior"], "deny");
    }
    host.supervisor.shutdown().await.unwrap();
}

#[tokio::test]
async fn explicit_mode_restores_saved_choices_and_model_change_clears_effort() {
    let host = Host::start(false).await;
    let Settlement::Loaded {
        target,
        effective_settings,
    } = host.load(Some("default")).await.unwrap()
    else {
        panic!("expected a loaded Claude session")
    };
    assert_eq!(effective_settings.mode.as_deref(), Some("default"));
    assert_eq!(effective_settings.model.as_deref(), Some("sonnet"));
    assert_eq!(effective_settings.effort.as_deref(), Some("low"));
    let board = ProviderIdentity::session_to_board(&target).unwrap();
    let before = host.hub.live_state(&board).await;
    let result = host
        .supervisor
        .settings_set(ProviderSettingsSetRequest {
            actor: target.clone().into(),
            target: target.clone(),
            setting: ProviderSettingName::Model,
            value: "haiku".into(),
            full_access_approval_id: None,
        })
        .await;
    let after = host.hub.live_session_overlay(&board).await;
    let snapshot = host.supervisor.owner_session_snapshot(&target).unwrap();
    assert!(
        result.is_ok(),
        "setter {result:?}, hub state before {before:?}, after {:?}, owner settings {:?}, history {:?}",
        after.map(|o| (o.state, o.model)),
        snapshot.projection.settings,
        snapshot.history
    );
    let saved = host
        .store
        .lock()
        .await
        .session_record(&target)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(saved.resume.requested_model.as_deref(), Some("haiku"));
    assert_eq!(saved.resume.requested_effort, None);
    host.supervisor.shutdown().await.unwrap();
}

#[tokio::test]
async fn reload_refuses_a_global_full_access_default() {
    let host = Host::start(false).await;
    let failure = host.load(None).await.unwrap_err();
    assert_eq!(
        failure.kind,
        ConversationOperationFailureKind::ProviderRejected
    );
    host.supervisor.shutdown().await.unwrap();
}

#[tokio::test]
async fn sdk_reset_keeps_live_calls_on_the_outer_handle_and_forks_from_the_saved_transcript() {
    let host = Host::start(false).await;
    let target = host.create().await;
    let receipt = host.root.path().join("fork-parent");
    // Side questions open a new bridge over the same SDK package.
    let module = host.root.path().join("sdk.mjs");
    let source = fs::read_to_string(&module).unwrap();
    fs::write(
        &module,
        format!(
            r#"{source}
        import {{ writeFileSync }} from 'node:fs';
        export function forkSession(parent) {{
            writeFileSync({}, parent);
            return {{ sessionId: {} }};
        }}"#,
            json!(receipt),
            json!(uuid::Uuid::now_v7())
        ),
    )
    .unwrap();

    for text in ["reset transcript", "continue"] {
        let operation = host
            .submit(&target, text, MessageDelivery::Auto)
            .await
            .unwrap();
        assert_eq!(host.completed(operation).await, "done");
    }
    let saved = host
        .store
        .lock()
        .await
        .session_record(&target)
        .await
        .unwrap()
        .unwrap();
    let inner = "01900000-0000-7000-8000-000000000099";
    assert_eq!(saved.target, target);
    assert_eq!(
        saved
            .resume
            .provider_resume_session_id
            .map(String::from)
            .as_deref(),
        Some(inner)
    );

    let answer = host
        .supervisor
        .side_question(
            target,
            uuid::Uuid::now_v7().to_string().parse().unwrap(),
            SideQuestionAction::Ask("why?".into()),
        )
        .await;
    assert_eq!(
        answer,
        SideQuestionReply::Answered {
            text: "side answer".into()
        }
    );
    assert_eq!(fs::read_to_string(receipt).unwrap(), inner);
    host.supervisor.shutdown().await.unwrap();
}

#[tokio::test]
async fn side_question_removes_the_ephemeral_fork_without_editing_parent_history() {
    let host = Host::start(false).await;
    let target = host.create().await;
    let board = ProviderIdentity::session_to_board(&target).unwrap();
    let before = host.hub.typed_items_snapshot_live(&board).await.unwrap();
    let answer = host
        .supervisor
        .side_question(
            target.clone(),
            uuid::Uuid::now_v7().to_string().parse().unwrap(),
            SideQuestionAction::Ask("why?".into()),
        )
        .await;
    assert_eq!(
        answer,
        SideQuestionReply::Answered {
            text: "side answer".into()
        }
    );
    let pending = host
        .store
        .lock()
        .await
        .pending_ephemeral_forks(&target.endpoint)
        .await
        .unwrap();
    assert!(pending.is_empty());
    assert_eq!(
        before,
        host.hub.typed_items_snapshot_live(&board).await.unwrap()
    );
    host.supervisor.shutdown().await.unwrap();
}

#[path = "claude_sdk_outcomes_test.rs"]
mod outcomes;

#[path = "claude_sdk_attachments_test.rs"]
mod attachments;

#[path = "claude_sdk_empty_restore_test.rs"]
mod empty_restore;
