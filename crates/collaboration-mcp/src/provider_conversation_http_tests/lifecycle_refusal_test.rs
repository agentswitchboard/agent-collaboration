//! Lifecycle refusals retain the provider's typed fields through the actual MCP HTTP path.
use super::*;
use collaboration_protocol::OperationId;

#[tokio::test]
async fn lifecycle_http_preserves_typed_refusal_fields_and_uncertainty() {
    let mut mismatches = Vec::new();
    for operation in ["resume", "close", "reopen"] {
        for effect in ["none", "unknown"] {
            // Arrange the established HTTP application fixture and its provider response.
            let temporary = tempfile::tempdir().expect("temporary service directory");
            let operation_id = OperationId::generate();
            let target =
                json!({"endpoint":provider_binding()["endpoint"],"sessionId":"provider-thread"});
            let failure = json!({
                "kind":"unsupportedCapability","stage":"binding","effect":effect,
                "message":format!("provider runtime does not advertise conversation {operation}"),
                "operationId":operation_id,"target":target
            });
            let backend =
                ScriptedProviderBackend::new().answer(operation, json!({"error":failure}));
            let identity = test_identity()
                .with_endpoints(vec![serde_json::from_value(provider_endpoint()).unwrap()])
                .unwrap()
                .with_provider_conversation_backend(Arc::new(backend.clone()));
            let (config, bearer) =
                control_caller_config(api_config(identity.build(), temporary.path()));
            let listener = ServedApi::tcp(&config).await;
            let client = authorized_client(&bearer);
            let mut request = json!({"operationId":operation_id,"target":target,
                "requestedBy":control_parent(),"approver":{"humanId":"fixture-operator"}});
            if operation == "resume" {
                request["workingDirectory"] = json!(temporary.path());
                request["requestedPolicy"] = json!({"access":"workspace-write"});
            }
            // Act through the real stateless HTTP route, tool, application and converter.
            let result = call_tool(
                &client,
                &listener,
                2,
                &format!("conversation_{operation}"),
                request,
            )
            .await;
            listener.stop().await;
            // Assert all typed fields are top-level and unknown is never forced to none.
            assert_eq!(
                result["result"]["isError"], true,
                "{operation}/{effect}: {result}"
            );
            let mut expected = failure;
            expected["mcpResult"] = json!("error");
            let actual = &result["result"]["structuredContent"];
            if actual != &expected {
                mismatches.push(format!(
                    "{operation}/{effect}: actual {actual}; expected {expected}"
                ));
            }
            assert_eq!(backend.calls().len(), 1);
            assert_eq!(backend.held_operations(), (0, 0));
        }
    }
    assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
}

fn authorized_client(bearer: &str) -> reqwest::Client {
    authorized_client_builder(bearer).build().unwrap()
}

fn authorized_client_builder(bearer: &str) -> reqwest::ClientBuilder {
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert(
        reqwest::header::AUTHORIZATION,
        format!("Bearer {bearer}").parse().unwrap(),
    );
    reqwest::Client::builder().default_headers(headers)
}

#[tokio::test]
async fn close_and_reopen_bind_the_parent_before_dispatch_and_only_accept_humans_on_the_owner_socket()
 {
    for operation in ["close", "reopen"] {
        let temporary = tempfile::tempdir().unwrap();
        let target = json!({"endpoint":provider_binding()["endpoint"],"sessionId":"worker"});
        let method = format!("conversation_{operation}");
        let body = |actor: Value| json!({"operationId":OperationId::generate(),"target":target,"requestedBy":actor,"approver":{"humanId":"owner"}});
        let human = json!({"humanId":"owner"});
        let backend = ScriptedProviderBackend::new();
        let application = test_identity()
            .with_endpoints(vec![serde_json::from_value(provider_endpoint()).unwrap()])
            .unwrap()
            .with_provider_conversation_backend(Arc::new(backend.clone()))
            .build();
        let mut other = control_parent();
        other["sessionId"] = json!("peer");
        let registry = Arc::new(collaboration_service::SessionMcpTokenRegistry::new());
        let parent = registry
            .mint_bound(serde_json::from_value(control_parent()).unwrap(), None)
            .unwrap();
        let peer = registry
            .mint_bound(serde_json::from_value(other.clone()).unwrap(), None)
            .unwrap();
        let mut config = api_config(application.clone(), temporary.path());
        config.mcp_token_authenticator = Some(registry.clone());
        let tcp = ServedApi::tcp(&config).await;
        let authenticated = authorized_client(parent.bearer_token());
        let peer_client = authorized_client(peer.bearer_token());
        let anonymous = reqwest::Client::new();
        for (client, actor, kind) in [
            (&authenticated, human.clone(), "notAuthorized"),
            (&authenticated, other, "notAuthorized"),
            (&peer_client, human.clone(), "notAuthorized"),
            (&peer_client, control_parent(), "notAuthorized"),
            (&anonymous, human.clone(), "notAuthorized"),
            // The Router started the parent, so it is told which server sends its token.
            (&anonymous, control_parent(), "authenticationRequired"),
        ] {
            let reply = call_tool(client, &tcp, 1, &method, body(actor)).await;
            assert_eq!(
                reply["result"]["structuredContent"]["kind"], kind,
                "{reply}"
            );
            assert!(backend.calls().is_empty());
        }

        let _answer = call_tool(&authenticated, &tcp, 2, &method, body(control_parent())).await;
        assert_eq!(backend.calls().len(), 1);
        assert_eq!(backend.calls()[0].1["requestedBy"], control_parent());
        tcp.stop().await;

        let mut owner = api_config(application, temporary.path());
        owner.mcp_token_authenticator = Some(registry);
        let path = temporary.path().join("control.sock");
        let unix = ServedApi::unix(&owner, &path);
        let unix_peer = authorized_client_builder(peer.bearer_token())
            .unix_socket(path)
            .build()
            .unwrap();
        let reply = call_tool(&unix_peer, &unix, 3, &method, body(human.clone())).await;
        assert_eq!(
            reply["result"]["structuredContent"]["kind"], "notAuthorized",
            "{reply}"
        );
        assert_eq!(backend.calls().len(), 1);
        let _answer = unix.call_tool(&method, body(human.clone())).await;
        assert_eq!(backend.calls().len(), 2);
        assert_eq!(backend.calls()[1].1["requestedBy"], human);
        unix.stop().await;
    }
}

#[tokio::test]
async fn saved_session_fork_stays_unsupported_for_every_external_provider_without_mutating_history()
{
    use collaboration_protocol::{
        ProviderIdentity, ProviderKind, ProviderRequestedPolicy, RouterAccess, SessionRef,
    };
    use switchboard_session_store::ProviderOperationStore;
    use switchboard_session_store_contracts::{
        ManagedEndpoint, ProviderRegistrationAttachment, ProviderRegistrationCreator,
        ProviderRegistrationLaunch, ProviderSessionBinding, ProviderSessionEnding,
        ProviderSessionRecord, SessionDesiredState, StoredEndCause, StoredSessionKind,
        StoredSessionSettlement,
    };
    for provider in ProviderKind::ALL {
        let temporary = tempfile::tempdir().unwrap();
        let mut store = ProviderOperationStore::open(&temporary.path().join("provider.sqlite"))
            .await
            .unwrap();
        let mut description = provider_endpoint();
        description["endpoint"]["endpointId"] = json!(provider.canonical_endpoint_id());
        description["channels"][0]["runtime"]["provider"] = json!(provider);
        let target: SessionRef = serde_json::from_value(
            json!({"endpoint":description["endpoint"],"sessionId":"fork-source"}),
        )
        .unwrap();
        let owner = ProviderIdentity::try_human("fixture-owner".to_owned()).unwrap();
        let record = ProviderSessionRecord {
            target: target.clone(),
            desired_state: SessionDesiredState::Open,
            account_profile_id: None,
            antigravity_account_id: (provider == ProviderKind::Antigravity)
                .then(|| "019f0000-0000-7000-8000-00000000c407".parse().unwrap()),
            working_directory: temporary.path().display().to_string().try_into().unwrap(),
            requested_policy: ProviderRequestedPolicy {
                access: RouterAccess::WorkspaceWrite,
            },
            created_by: owner.clone(),
            approver: owner,
            updated_at_ms: 1,
            resume: Default::default(),
        };
        let attachment = ProviderRegistrationAttachment {
            machine_id: "019f0000-0000-7000-8000-00000000c401".parse().unwrap(),
            enrollment_id: "019f0000-0000-7000-8000-00000000c402".parse().unwrap(),
            organization_id: "019f0000-0000-7000-8000-00000000c403".parse().unwrap(),
            workspace_id: "019f0000-0000-7000-8000-00000000c404".parse().unwrap(),
        };
        let launch = ProviderRegistrationLaunch {
            central_grant_origin: false,
            agent_program: ManagedEndpoint::Provider(provider).expected_harness(),
            session_kind: StoredSessionKind::Ordinary {},
            creator: ProviderRegistrationCreator::RouterOperator,
        };
        let binding =
            ProviderSessionBinding::new("019f0000-0000-7000-8000-00000000c405".parse().unwrap());
        store
            .record_provider_launch(&record, &attachment, &launch)
            .await
            .unwrap();
        store
            .save_provider_registration(&target, &attachment, &binding, 2)
            .await
            .unwrap();
        let store = Arc::new(tokio::sync::Mutex::new(store));
        let backend = ScriptedProviderBackend::new();
        let identity = test_identity()
            .with_endpoints(vec![serde_json::from_value(description).unwrap()])
            .unwrap()
            .with_provider_operation_store(store.clone())
            .with_provider_conversation_backend(Arc::new(backend.clone()));
        let (config, bearer) =
            control_caller_config(api_config(identity.build(), temporary.path()));
        let listener = ServedApi::tcp(&config).await;
        let client = authorized_client(&bearer);
        for state in [
            SessionDesiredState::Open,
            SessionDesiredState::Closed { closed_at_ms: 3 },
            SessionDesiredState::Archived,
        ] {
            let before = {
                let mut store = store.lock().await;
                match state {
                    SessionDesiredState::Open => {}
                    SessionDesiredState::Closed { .. } => assert!(
                        store
                            .set_session_desired_state(&target, state, 3)
                            .await
                            .unwrap()
                    ),
                    SessionDesiredState::Archived => assert!(
                        store
                            .settle_provider_registration(
                                &target,
                                &attachment,
                                &ProviderSessionEnding::Settled {
                                    central_session_id: binding.central_session_id.clone(),
                                    settlement: StoredSessionSettlement::Ended {
                                        cause: StoredEndCause::EndedForGood {},
                                        time: "2026-12-25T18:00:00.000Z"
                                            .to_owned()
                                            .try_into()
                                            .unwrap()
                                    },
                                },
                                4
                            )
                            .await
                            .unwrap()
                    ),
                }
                store.session_record(&target).await.unwrap().unwrap()
            };
            assert_eq!(before.desired_state, state);
            let request = json!({
                "operationId": OperationId::generate(),
                "endpoint": target.endpoint,
                "fork": target.session_id,
                "createdBy": control_parent(),
                "mode": "auto",
                "access": "workspace-write",
                "workingDirectory": temporary.path(),
            });
            let response = call_tool(&client, &listener, 1, "conversation_create", request).await;
            let refusal = &response["result"]["structuredContent"];
            assert_eq!(
                refusal["kind"], "unsupportedCapability",
                "{provider:?} {state:?}: {response}"
            );
            assert_eq!(refusal["field"], "fork");
            assert_eq!(refusal["effect"], "none");
            assert!(backend.calls().is_empty());
            assert_eq!(
                store.lock().await.session_record(&target).await.unwrap(),
                Some(before)
            );
        }
        listener.stop().await;
    }
}
