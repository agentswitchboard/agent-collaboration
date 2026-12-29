//! Rebuild the enrolled Mac with no live harness, keeping Central and SQLite.
//! Drive actual register, close, reopen and end calls on the machine link.
//! Direct offers enter at custody's validated-delivery boundary.
use super::{
    CentralWorkOutcome, CloseReport, DialAddress, EndFleetSession, EndFleetSessionReply,
    EndFleetSessionRpc, EndSessionTarget, JoinedRegistration, KnownRecipient,
    ProviderOperationStore, ProviderSessionRecord, RouterEndCause, RuntimeClock, SqlValue,
    Statement,
};
use crate::joined_remote_create_stack::fixture::EnrolledFixtureKey;
use central_link_client::ValidatedDeliveryOffer;
use central_link_protocol::{DeliveryMessage, DirectOfferBody, DirectOfferMessage, TimeLeft};
use codex_router_host::recipient_session_inventory::ManagedProviderSessionInventory;
use codex_router_secret_store::data_key_custody::KeychainDataKeyCustody;
use collaboration_protocol::{
    ConversationCreateRequest, NativeSessionScope, NativeSessionSource, NativeSessionView,
    ProviderRequestedPolicy, ProviderRequestedSettings, ProviderSessionListParams,
    ProviderSessionState, ProviderSessionSummary, RouterAccess, SessionRef,
};
use collaboration_service::{ApplicationFixture, ResultByteBudget};
use serde_json::json;
use std::sync::Arc;
use switchboard_credentials_store::CredentialsStore;
use switchboard_machine_core_store::{
    InboxDecision, InboxRefusalReason, InboxStore, MACHINE_LOCAL_DATABASE, MachineLocalStore,
};
use switchboard_message_custody::{
    recipient_inbox::{InboxOfferResult, RecipientInbox},
    recipient_sessions::{
        CombinedRecipientSessionDirectory, InventoryRead, RecipientSessionSources,
        SessionInventory, SessionInventoryAnswer,
    },
};
use switchboard_session_registration::{
    OperatorWorkspaceSelection, ProviderSessionRegistration, ProviderStartAuthority,
    SessionCloseReopenError, SessionCloseSaved, SessionControlCaller, SessionReopenSaved,
};
use switchboard_session_store_contracts::SessionDesiredState;
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;
use workspace_ids::{AdmittedLocalSession, CentralSessionId, SessionId};
use workspace_model::central_mail::{MessageBody, MessageDelivery, MessageSender, MessageState};

const SERVICE: &str = "019f0000-0000-7000-8000-00000000da01";
const EPOCH: &str = "019f0000-0000-7000-8000-00000000da02";
const BEFORE: &str = "019f0000-0000-7000-8000-00000000da03";
const AFTER: &str = "019f0000-0000-7000-8000-00000000da04";
const REOPENED: &str = "019f0000-0000-7000-8000-00000000da05";
const ARCHIVED: &str = "019f0000-0000-7000-8000-00000000da06";

struct MacSessions {
    registration: ProviderSessionRegistration,
    store: Arc<Mutex<ProviderOperationStore>>,
}

impl JoinedRegistration {
    async fn restart_mac(mut self) -> Self {
        assert_eq!(self.mac.system.close().await, CloseReport::Closed);
        let address = self
            .central
            .url(self.central.organization_id.as_str())
            .replacen("http://", "ws://", 1);
        self.mac = self
            .enrolled
            .start(
                DialAddress::test_loopback(&address).unwrap(),
                self.clock.clone(),
                Arc::new(KnownRecipient(self.enrolled.address.session_id.clone())),
                None,
            )
            .await;
        assert_eq!(
            self.registered_link().enrollment().machine_id,
            self.enrolled.address.machine_id
        );
        self
    }

    async fn open_sessions(&self) -> MacSessions {
        let root = self.enrolled.root();
        let store = Arc::new(Mutex::new(
            ProviderOperationStore::open(&self.session_database)
                .await
                .unwrap(),
        ));
        let credentials = CredentialsStore::open_in_directory(root).await.unwrap();
        let registration = ProviderSessionRegistration::new(
            self.mac.system.central_calls(),
            KeychainDataKeyCustody::with_keychain(
                root.join("secrets"),
                Arc::new(EnrolledFixtureKey),
            ),
            store.clone(),
            Arc::new(Mutex::new(credentials)),
            self.clock.clone(),
            None,
        );
        MacSessions {
            registration,
            store,
        }
    }

    async fn assert_central_state(&self, id: &CentralSessionId, expected: &str) {
        let runtime = self
            .central
            .host
            .central(&self.central.organization_id)
            .await
            .unwrap();
        let rows = runtime.runtime().statement_host().read(Statement {
            sql: "SELECT session_state, CASE WHEN closed_at IS NULL THEN 'clear' ELSE 'saved' END FROM actor_machine_sessions WHERE central_session_id = ?",
            args: vec![SqlValue::Text(id.to_string())],
        }).await.unwrap().rows;
        let closure = if expected == "closed" {
            "saved"
        } else {
            "clear"
        };
        assert_eq!(
            rows,
            vec![vec![
                SqlValue::Text(expected.to_owned()),
                SqlValue::Text(closure.to_owned())
            ]]
        );
    }

    async fn archive(&self, id: &CentralSessionId) {
        let link = self.registered_link();
        let result = self
            .mac
            .system
            .central_calls()
            .call_on::<EndFleetSessionRpc>(
                &link,
                link.enrollment().organization_id.clone(),
                EndFleetSession {
                    target: EndSessionTarget::CentralId {
                        session_id: id.clone(),
                        attachment_generation:
                            fleet_identity_protocol::AttachmentGeneration::INITIAL,
                    },
                    cause: RouterEndCause::EndedForGood {},
                },
                self.deadline(),
            )
            .await;
        assert!(
            matches!(result, CentralWorkOutcome::Answered(EndFleetSessionReply::Settled { central_session_id, .. }) if central_session_id == *id)
        );
        self.assert_central_state(id, "ended").await;
    }

    async fn assert_inbox(&self, address: &workspace_ids::SessionRef, expected: &[&str]) {
        let caller = AdmittedLocalSession::admitted_by_local_session_directory(address.clone());
        let page = self
            .mac
            .front
            .custody()
            .unwrap()
            .read_inbox(caller, 20)
            .await
            .unwrap();
        let mut ids = page
            .messages()
            .iter()
            .map(|message| {
                assert_eq!(&message.target, address);
                let MessageBody::Direct { body, .. } = &message.body else {
                    panic!("expected a direct message")
                };
                assert_eq!(body.as_str(), message.message_id.as_str());
                message.message_id.as_str()
            })
            .collect::<Vec<_>>();
        ids.sort_unstable();
        assert_eq!(ids, expected);
    }
}

impl MacSessions {
    async fn register(
        &self,
        stack: &JoinedRegistration,
        target: &SessionRef,
        operation: &str,
    ) -> CentralSessionId {
        let actor: collaboration_protocol::ProviderIdentity =
            serde_json::from_value(json!({"humanId":"saved-states-owner"})).unwrap();
        let request = ConversationCreateRequest {
            session_kind: None,
            operation_id: operation.to_owned().try_into().unwrap(),
            endpoint: target.endpoint.clone(),
            generation: None,
            working_directory: "/fixture/saved-states".to_owned().try_into().unwrap(),
            requested_policy: ProviderRequestedPolicy {
                access: RouterAccess::WriteRestricted,
            },
            settings: Some(ProviderRequestedSettings {
                mode: Some("plan".to_owned()),
                ..Default::default()
            }),
            created_by: actor.clone(),
            approver: actor,
            work_roots: vec![],
            target_machine_id: None,
            full_access_approval_id: None,
        };
        let admitted = self
            .registration
            .admit_fixture_start(
                request,
                ProviderStartAuthority::Operator {
                    workspace: OperatorWorkspaceSelection::Named(stack.workspace.clone()),
                },
            )
            .unwrap();
        let (request, prepared) = self.registration.prepare_start(admitted).await.unwrap();
        let launch = prepared.with_record(move |target, updated_at_ms| ProviderSessionRecord {
            account_profile_id: None,
            antigravity_account_id: (String::from(target.endpoint.endpoint_id.clone())
                == "antigravity-local")
                .then(|| "019f0000-0000-7000-8000-00000000da07".parse().unwrap()),
            desired_state: SessionDesiredState::Open,
            target,
            working_directory: request.working_directory,
            requested_policy: request.requested_policy,
            created_by: request.created_by,
            approver: request.approver,
            updated_at_ms,
            resume: Default::default(),
        });
        launch
            .register_opening(target.clone(), &CancellationToken::new())
            .await
            .unwrap();
        self.registration
            .registered_central_session_id(target)
            .await
            .unwrap()
            .unwrap()
    }

    async fn assert_inventory(
        &self,
        stack: &JoinedRegistration,
        target: &SessionRef,
        expected: ProviderSessionState,
    ) {
        let endpoint = &target.endpoint;
        let program = String::from(endpoint.endpoint_id.clone());
        let channel = if program == "codex-local" {
            json!({"kind":"nativeCodex", "transport":"unixWebSocket","path":"native.sock","schemaDigest":null,"generation":null})
        } else {
            let provider = match program.as_str() {
                "claude-local" => "claudeCode",
                "cursor-local" => "cursor",
                "antigravity-local" => "antigravity",
                _ => panic!("unexpected fixture endpoint"),
            };
            json!({
                "kind":"externalProvider", "transport":"stdioAcp", "bindingId":"fixture-binding",
                "bindingGeneration":7, "runtime":{"provider":provider,"runtimeName":"fixture"},
                "capabilities":[{"name":"create","status":"supported","evidence":"advertised"}]
            })
        };
        let description = serde_json::from_value(json!({
            "endpoint": endpoint, "label":"Test agent","availability":{"state":"unprobed"},
            "channels":[channel]
        }))
        .unwrap();
        let application = ApplicationFixture::new(SERVICE, EPOCH)
            .unwrap()
            .with_clock(stack.clock.clone())
            .with_provider_operation_store(self.store.clone())
            .with_endpoints(vec![description])
            .unwrap()
            .build();
        let page = application
            .sessions()
            .provider_session_list(
                ProviderSessionListParams {
                    endpoint: endpoint.clone(),
                    view: NativeSessionView::Stored,
                    scope: NativeSessionScope::Any,
                    source: NativeSessionSource::All,
                    query: Some(String::from(target.session_id.clone())),
                    page_size: 20,
                    cursor: None,
                },
                ResultByteBudget::new(1_000_000, 0),
            )
            .await
            .unwrap();
        assert!(
            matches!(page.sessions.as_slice(), [ProviderSessionSummary::HostedProvider { state, target: observed, .. }] if *state == expected && observed == target),
            "{program}: {expected:?}, got {:?}",
            page.sessions
        );
    }

    async fn offer(
        &self,
        stack: &JoinedRegistration,
        target: &workspace_ids::SessionRef,
        id: &str,
    ) -> InboxDecision {
        let managed = ManagedProviderSessionInventory::new(
            SERVICE.to_owned().try_into().unwrap(),
            Some(self.store.clone()),
            None,
        )
        .unwrap();
        let directory = CombinedRecipientSessionDirectory::new(RecipientSessionSources {
            codex: Arc::new(Sightings(0)),
            managed_providers: Arc::new(managed),
            claude_terminal: Arc::new(Sightings(0)),
            antigravity_cli: Arc::new(Sightings(0)),
        })
        .with_admitted_interactive_sessions(Arc::new(Sightings(1)));
        let store = MachineLocalStore::open(&stack.enrolled.root().join(MACHINE_LOCAL_DATABASE))
            .await
            .unwrap();
        let mut inbox = RecipientInbox::new(
            InboxStore::new(store),
            target.machine_id.clone(),
            Arc::new(directory),
            stack.clock.clone(),
        );
        let message = DeliveryMessage::Direct(DirectOfferMessage {
            message_id: id.parse().unwrap(),
            sender: MessageSender::Central,
            target: target.clone(),
            body: DirectOfferBody::Direct {
                body: id.to_owned().try_into().unwrap(),
                delivery: MessageDelivery::Auto,
                reply_to: None,
            },
            state: MessageState::Queued,
            source: None,
        });
        let offer = ValidatedDeliveryOffer::new(
            Box::new(message),
            Some(TimeLeft::try_from(123_000).unwrap()),
        )
        .unwrap();
        let InboxOfferResult::Recorded { decision } = inbox
            .receive_offer(offer, stack.clock.utc_now())
            .await
            .unwrap()
        else {
            panic!("fresh offer was not settled")
        };
        decision
    }
}

// An independent admitted sighting must never reopen the saved recipient.
struct Sightings(usize);
impl SessionInventory for Sightings {
    fn lookup_session<'a>(&'a self, _: &'a SessionId) -> InventoryRead<'a> {
        Box::pin(std::future::ready(SessionInventoryAnswer::Complete(self.0)))
    }
}

fn target(endpoint: &str, id: &str) -> SessionRef {
    serde_json::from_value(json!({
        "endpoint":{"serviceId":SERVICE,"endpointId":endpoint},
        "sessionId":id
    }))
    .unwrap()
}

async fn close_restart_reopen_archive(endpoint: &str) {
    use SessionCloseReopenError::{NotAuthorized, SessionArchived, SessionClosed};
    use SessionControlCaller::RouterOperator;

    let stack = JoinedRegistration::start().await;
    let worker = target(endpoint, "019f0000-0000-7000-8000-00000000da08");
    let peer = target("claude-local", "019f0000-0000-7000-8000-00000000da09");
    let address = workspace_ids::SessionRef {
        machine_id: stack.enrolled.address.machine_id.clone(),
        session_id: String::from(worker.session_id.clone()).parse().unwrap(),
    };
    let sessions = stack.open_sessions().await;
    let id = sessions
        .register(&stack, &worker, "019f0000-0000-7000-8000-00000000da10")
        .await;
    sessions
        .register(&stack, &peer, "019f0000-0000-7000-8000-00000000da11")
        .await;
    stack.assert_central_state(&id, "active").await;
    drop(sessions);

    // First restart leaves the session open and unloaded. No harness is installed.
    let stack = stack.restart_mac().await;
    let sessions = stack.open_sessions().await;
    let registration = &sessions.registration;
    assert_eq!(registration.require_open_session(&worker).await, Ok(()));
    sessions
        .assert_inventory(&stack, &worker, ProviderSessionState::Unloaded)
        .await;
    assert_eq!(
        sessions.offer(&stack, &address, BEFORE).await,
        InboxDecision::Accepted
    );
    assert_eq!(
        registration
            .close_registered_session(&worker, SessionControlCaller::Session(&peer))
            .await,
        Err(NotAuthorized)
    );
    stack.assert_central_state(&id, "active").await;
    assert_eq!(
        registration.session_desired_state(&worker).await,
        Ok(Some(SessionDesiredState::Open))
    );
    assert_eq!(
        registration
            .close_registered_session(&worker, RouterOperator)
            .await,
        Ok(SessionCloseSaved::Closed)
    );
    stack.assert_central_state(&id, "closed").await;
    let closed = registration
        .session_desired_state(&worker)
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(closed, SessionDesiredState::Closed { .. }));
    sessions
        .assert_inventory(&stack, &worker, ProviderSessionState::Closed)
        .await;
    assert!(
        stack
            .mac
            .front
            .custody()
            .unwrap()
            .waiting_for_session(address.clone())
            .await
            .unwrap()
            .is_empty()
    );
    stack.assert_inbox(&address, &[BEFORE]).await;
    drop(sessions);

    let stack = stack.restart_mac().await;
    let sessions = stack.open_sessions().await;
    let registration = &sessions.registration;
    assert_eq!(
        registration.session_desired_state(&worker).await,
        Ok(Some(closed))
    );
    assert_eq!(
        registration.require_open_session(&worker).await,
        Err(SessionClosed)
    );
    sessions
        .assert_inventory(&stack, &worker, ProviderSessionState::Closed)
        .await;
    let refusal = InboxDecision::Refused {
        reason: InboxRefusalReason::SessionClosed,
    };
    assert_eq!(sessions.offer(&stack, &address, AFTER).await, refusal);
    stack.assert_inbox(&address, &[BEFORE]).await;
    assert_eq!(
        registration
            .close_registered_session(&worker, RouterOperator)
            .await,
        Ok(SessionCloseSaved::AlreadyClosed)
    );
    assert_eq!(
        registration
            .reopen_registered_session(&worker, SessionControlCaller::Session(&peer))
            .await,
        Err(NotAuthorized)
    );
    stack.assert_central_state(&id, "closed").await;
    assert_eq!(
        registration.session_desired_state(&worker).await,
        Ok(Some(closed))
    );
    assert_eq!(
        registration
            .reopen_registered_session(&worker, RouterOperator)
            .await,
        Ok(SessionReopenSaved::Reopened)
    );
    assert_eq!(
        registration
            .reopen_registered_session(&worker, RouterOperator)
            .await,
        Ok(SessionReopenSaved::AlreadyOpen)
    );
    stack.assert_central_state(&id, "active").await;
    assert_eq!(
        registration.session_desired_state(&worker).await,
        Ok(Some(SessionDesiredState::Open))
    );
    assert_eq!(registration.require_open_session(&worker).await, Ok(()));
    sessions
        .assert_inventory(&stack, &worker, ProviderSessionState::Unloaded)
        .await;
    assert_eq!(
        sessions.offer(&stack, &address, REOPENED).await,
        InboxDecision::Accepted
    );
    stack.assert_inbox(&address, &[BEFORE, REOPENED]).await;

    // A closed target may be archived. The next control reply mirrors that
    // authoritative ending; the subsequent restart must not need the credential.
    assert_eq!(
        registration
            .close_registered_session(&worker, RouterOperator)
            .await,
        Ok(SessionCloseSaved::Closed)
    );
    stack.archive(&id).await;
    assert_eq!(
        registration
            .reopen_registered_session(&worker, RouterOperator)
            .await,
        Err(SessionArchived)
    );
    assert_eq!(
        registration.session_desired_state(&worker).await,
        Ok(Some(SessionDesiredState::Archived))
    );
    drop(sessions);

    let stack = stack.restart_mac().await;
    let sessions = stack.open_sessions().await;
    let registration = &sessions.registration;
    assert_eq!(
        registration.require_open_session(&worker).await,
        Err(SessionArchived)
    );
    assert_eq!(
        registration
            .reopen_registered_session(&worker, RouterOperator)
            .await,
        Err(SessionArchived)
    );
    sessions
        .assert_inventory(&stack, &worker, ProviderSessionState::Archived)
        .await;
    assert_eq!(sessions.offer(&stack, &address, ARCHIVED).await, refusal);
    stack.assert_inbox(&address, &[BEFORE, REOPENED]).await;
    stack.assert_central_state(&id, "ended").await;
    drop(sessions);
    stack.close().await;
}

#[tokio::test]
async fn claude_close_reopen_survives_restart() {
    Box::pin(close_restart_reopen_archive("claude-local")).await;
}

#[tokio::test]
async fn cursor_close_reopen_survives_restart() {
    Box::pin(close_restart_reopen_archive("cursor-local")).await;
}

#[tokio::test]
async fn antigravity_close_reopen_survives_restart() {
    Box::pin(close_restart_reopen_archive("antigravity-local")).await;
}

#[tokio::test]
async fn codex_close_reopen_survives_restart() {
    Box::pin(close_restart_reopen_archive("codex-local")).await;
}
