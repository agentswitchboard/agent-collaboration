impl HostConversationFixture {
    pub(super) async fn start(
        root: &Path,
        system: &MessageSystem,
        clock: Arc<ManualClock>,
        custody: KeychainDataKeyCustody,
    ) -> Self {
        let launch = crate::external_provider_runtime::acp_scripted_fixture::launch_fixture_agent(
            "permission-mode-agent.ts",
            vec![
                root.join("provider.json").display().to_string(),
                "claude".to_owned(),
                "grants-directories".to_owned(),
            ],
        );
        Self::start_with_launch(root, system, clock, custody, launch).await
    }

    pub(super) async fn start_with_launch(
        root: &Path,
        system: &MessageSystem,
        clock: Arc<ManualClock>,
        custody: KeychainDataKeyCustody,
        launch: crate::ExternalProviderLaunch,
    ) -> Self {
        Self::start_with_provider(
            root,
            system,
            clock,
            custody,
            launch,
            Arc::new(acp_provider_adapters::ClaudeAcpBehavior::new(
                acp_provider_adapters::ClaudeSkillSource::Annotated,
            )),
            "claude-local",
            ProviderKind::ClaudeCode,
        )
        .await
    }

    pub(super) async fn start_antigravity_with_launch(
        root: &Path,
        system: &MessageSystem,
        clock: Arc<ManualClock>,
        custody: KeychainDataKeyCustody,
        launch: crate::ExternalProviderLaunch,
    ) -> Self {
        Self::start_with_provider(
            root,
            system,
            clock,
            custody,
            launch,
            Arc::new(acp_provider_adapters::AntigravityAcpBehavior::default()),
            "antigravity-local",
            ProviderKind::Antigravity,
        )
        .await
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "Test fixture parameterizes provider kind, endpoint id, and launch behavior."
    )]
    async fn start_with_provider(
        root: &Path,
        system: &MessageSystem,
        clock: Arc<ManualClock>,
        custody: KeychainDataKeyCustody,
        launch: crate::ExternalProviderLaunch,
        behavior: Arc<dyn acp_client_runtime::ProviderBehavior>,
        endpoint_id: &str,
        provider_kind: ProviderKind,
    ) -> Self {
        let mut binding = super::super::tests::binding();
        binding.endpoint.endpoint_id = EndpointId::try_from(endpoint_id.to_owned()).unwrap();
        binding.runtime.provider = provider_kind;
        let store = Arc::new(Mutex::new(
            ProviderOperationStore::open(&root.join("provider.sqlite"))
                .await
                .unwrap(),
        ));
        let runtime = if provider_kind == ProviderKind::Antigravity {
            let mut config = crate::ExternalProviderLaunchBinding::antigravity(
                launch.executable,
                launch.arguments,
            )
            .unwrap();
            config
                .register_fixture_profile(
                    root,
                    uuid::Uuid::from_u128(0x00000000000070008000000000000001),
                )
                .await
                .unwrap();
            let endpoint = message_board::SessionEndpointRef {
                service_id: message_board::ServiceId::try_from(String::from(
                    binding.endpoint.service_id.clone(),
                ))
                .unwrap(),
                endpoint_id: message_board::EndpointId::try_from(endpoint_id.to_owned()).unwrap(),
            };
            let hub = Arc::new(switchboard_session_events::ProviderSessionEventHub::new(
                clock.clone(),
                crate::provider_test_support::registration_scope(store.clone()),
            ));
            let (provider, profile) = crate::provider_startup_composition::start_fixture_profiles(
                &config,
                &store,
                &binding.endpoint,
                Vec::new(),
                hub,
                endpoint,
                clock.clone(),
            )
            .await
            .unwrap()
            .pop()
            .unwrap();
            let mut entry = provider.into_binding(binding.clone());
            entry.profile = Some(profile);
            entry
        } else {
            crate::ExternalProviderRuntime::initialize(launch, behavior, clock.clone())
                .await
                .unwrap()
                .into_binding(binding.clone())
        };
        let supervisor = Arc::new(
            crate::ExternalProviderSupervisor::new(vec![runtime], store.clone(), clock.clone())
                .unwrap(),
        );
        let credentials = Arc::new(Mutex::new(
            switchboard_credentials_store::CredentialsStore::open_in_directory(root)
                .await
                .unwrap(),
        ));
        supervisor.require_central_start_authority(
            store.clone(),
            system.central_calls(),
            custody,
            credentials,
            root,
        );
        let application = ApplicationFixture::new(
            &String::from(binding.endpoint.service_id.clone()),
            &String::from(binding.generation.service_epoch.clone()),
        )
        .unwrap()
        .with_clock(clock)
        .with_provider_conversation_backend(supervisor.clone())
        .build();
        Self {
            application,
            supervisor,
            store,
            binding,
        }
    }

    async fn assert_refusal(
        &self,
        root: &Path,
        claimed_actor: ProviderIdentity,
        kind: ConversationOperationFailureKind,
        expected_message: &str,
    ) {
        let operation_id = OperationId::generate();
        let outcome = self
            .application
            .conversations()
            .conversation_create(ConversationCreateRequest {
                session_kind: None,
                operation_id: operation_id.clone(),
                endpoint: self.binding.endpoint.clone(),
                generation: None,
                working_directory: root.display().to_string().try_into().unwrap(),
                created_by: claimed_actor.clone(),
                approver: claimed_actor,
                requested_policy: ProviderRequestedPolicy {
                    access: RouterAccess::WriteRestricted,
                },
                settings: Some(ProviderRequestedSettings {
                    mode: Some("plan".to_owned()),
                    ..Default::default()
                }),
                work_roots: Vec::new(),

                target_machine_id: None,
                full_access_approval_id: None,
            })
            .await;
        let Err(ConversationFailure::Operation(refusal)) = outcome else {
            panic!("expected a Host start refusal")
        };
        assert_eq!(refusal.kind, kind);
        assert_eq!(refusal.stage, ConversationOperationFailureStage::Validation);
        assert_eq!(refusal.effect, ProviderOperationEffect::None);
        assert!(String::from(refusal.message).contains(expected_message));
        assert!(
            self.store
                .lock()
                .await
                .inspect(&operation_id)
                .await
                .unwrap()
                .is_none(),
            "the refused operation was admitted",
        );
    }

    async fn assert_no_session_new_or_rows(self, root: &Path) {
        self.supervisor.shutdown().await.unwrap();
        assert!(
            !root.join("provider.json").exists(),
            "a refused start reached the scripted agent",
        );
        // Read the underlying store so this also observes hidden Launched rows.
        let mut readback = SqliteConnection::connect_with(
            &SqliteConnectOptions::new()
                .filename(root.join("provider.sqlite"))
                .read_only(true),
        )
        .await
        .unwrap();
        let operations: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM provider_operations")
            .fetch_one(&mut readback)
            .await
            .unwrap();
        let sessions: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM provider_session_records")
            .fetch_one(&mut readback)
            .await
            .unwrap();
        assert_eq!(operations, 0);
        assert_eq!(sessions, 0);
        readback.close().await.unwrap();
    }
}
