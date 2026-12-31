use super::*;
impl V10Stack {
    /// Starts the Host's collaboration runtime over the stack's roots: a new Router run.
    pub(in super::super) async fn start_runtime(&mut self) {
        let (ticket_ready, ready) = watch::channel(false);
        self.ticket_ready = ready;
        let mac_slot = self
            .real_recipients
            .then(|| Arc::new(std::sync::Mutex::new(None)));
        let fixture = observed_message_system_fixture_with_mode(
            Arc::clone(&self.enrolled),
            self.link.clone(),
            self.clock.clone(),
            ticket_ready,
            self.real_recipients,
            mac_slot.clone(),
        );
        self.start_runtime_with_fixture(fixture).await;
        self.mac = mac_slot.and_then(|slot| slot.lock().expect("mac handle slot").take());
    }

    pub(super) async fn start_runtime_with_fixture(&mut self, fixture: HostMessageSystemFixture) {
        self.start_configured(fixture, self.providers(), self.clock.clone())
            .await;
    }

    pub(in super::super) async fn prepare_saved(clock: Arc<ManualClock>) -> Self {
        Self::prepare_sessions(Exposure::LoopbackOnly, StackSessions::Saved, clock).await
    }

    pub(in super::super) async fn start_real_provider(
        clock: Arc<dyn RuntimeClock>,
        provider: codex_router_host::ExternalProviderLaunchBinding,
    ) -> Self {
        // Central's test authority requires a ManualClock. Align its issuance epoch with
        // the real Host clock at setup so the live gate uses a fresh, finite ticket.
        let mut stack = Self::prepare_saved(Arc::new(ManualClock::new(clock.utc_now()))).await;
        let (ticket_ready, ready) = watch::channel(false);
        stack.ticket_ready = ready;
        let fixture = observed_message_system_fixture(
            stack.enrolled.clone(),
            stack.link.clone(),
            clock.clone(),
            ticket_ready,
        );
        let mut providers = stack.providers();
        providers.push(codex_router_host::ExternalProviderStartup::Launch(
            Box::new(provider),
        ));
        stack.start_configured(fixture, providers, clock).await;
        stack
    }

    pub(super) async fn start_configured(
        &mut self,
        fixture: HostMessageSystemFixture,
        providers: Vec<codex_router_host::ExternalProviderStartup>,
        clock: Arc<dyn RuntimeClock>,
    ) {
        let inputs = CollaborationRuntimeInputs {
            mcp_stdio_bridge: None,
            directory: self.collaboration.clone(),
            codex_home: self.router_root.join("codex"),
            backend_socket: self.router_root.join("b.sock"),
            mcp_bind: self.mcp_bind,
            native_schema: None,
            peer_registry_directory: Some(self.router_root.join("peers")),
            remote_control_server_name: None,
            owner_human_id: Some(self.owner_human.clone()),
        };
        let message_start = MessageSystemTestStart {
            router_root: self.router_root.clone(),
            message_system: fixture,
            local_owner_proofs: self.proofs.verifier(),
            tailscale: self.tailscale.clone(),
            session_key_custody: Some(self.session_key_custody.clone()),
        };
        let runtime = if self.real_recipients {
            CollaborationRuntime::runtime_test_start_with_authenticated_message_system(
                inputs,
                providers,
                message_start,
                clock,
            )
            .await
            .expect("authenticated runtime")
        } else {
            CollaborationRuntime::runtime_test_start_with_message_system(
                inputs,
                providers,
                message_start,
                clock,
            )
            .await
            .expect("runtime")
        };
        self.runtime = Some(runtime);
    }

    pub(super) fn providers(&self) -> Vec<codex_router_host::ExternalProviderStartup> {
        let mut providers = vec![
            codex_router_host::ExternalProviderStartup::unavailable(
                collaboration_protocol::ProviderKind::Cursor,
                "fixture provider is not installed".to_owned(),
                "none needed: the stack reads seeded sessions".to_owned(),
            )
            .expect("unavailable provider"),
        ];
        if let Some(receipt) = &self.live_agent {
            if receipt.ends_with("cursor-offers") {
                let binding = codex_router_host::ExternalProviderLaunchBinding::cursor(
                    node_test_fixture::node_executable().expect("Node"),
                    vec![
                        BEHAVIOR_AGENT.to_owned(),
                        receipt
                            .with_file_name("cursor-offers")
                            .display()
                            .to_string(),
                        "client-offers".into(),
                        "cursor_login".into(),
                    ],
                )
                .expect("scripted Cursor");
                return vec![codex_router_host::ExternalProviderStartup::Launch(
                    Box::new(binding),
                )];
            }
            if self.real_recipients || receipt.ends_with("daily-commands") {
                let scenario = if self.real_recipients {
                    "notices"
                } else {
                    "daily"
                };
                providers.push(codex_router_host::ExternalProviderStartup::Launch(
                    Box::new(crate::provider_fixture_launch::host_sdk(receipt, scenario)),
                ));
            } else {
                let binding = codex_router_host::ExternalProviderLaunchBinding::cursor(
                    node_test_fixture::node_executable().expect("Node"),
                    vec![
                        BEHAVIOR_AGENT.to_owned(),
                        receipt.display().to_string(),
                        "lifecycle".into(),
                        "cursor_login".into(),
                    ],
                )
                .expect("live ACP agent");
                return vec![codex_router_host::ExternalProviderStartup::Launch(
                    Box::new(binding),
                )];
            }
        }
        providers
    }

    /// The runtime's managed provider supervisor.
    pub(in super::super) fn supervisor(
        &self,
    ) -> Arc<codex_router_host::ExternalProviderSupervisor> {
        self.runtime
            .as_ref()
            .and_then(CollaborationRuntime::provider_supervisor_for_test)
            .expect("a live stack runs a provider supervisor")
    }

    pub(in super::super) fn runtime(&self) -> &CollaborationRuntime {
        self.runtime.as_ref().expect("runtime is running")
    }

    pub(in super::super) fn live_endpoint(&self) -> &'static str {
        if self
            .live_agent
            .as_ref()
            .is_some_and(|p| p.ends_with("agent-receipt"))
            && !self.real_recipients
        {
            "cursor-local"
        } else {
            "claude-local"
        }
    }
    pub(in super::super) fn live_agent_receipt(&self) -> &Path {
        self.live_agent
            .as_deref()
            .expect("live stack has an agent receipt file")
    }

    pub(in super::super) async fn renew_mac_credential(&self) {
        let bearer = self
            .central
            .grant_machine_token(self.machine.as_str(), &self.enrollment_id)
            .await
            .expect("renewed machine bearer");
        self.mac
            .as_ref()
            .expect("real-recipient stack has mac handles")
            .refresh
            .renew(switchboard_machine_enrollment::SecretValue::new(bearer).expect("valid bearer"));
    }

    /// The owner, as the person who requests and approves the stack's operator starts.
    pub(in super::super) fn owner(&self) -> ProviderIdentity {
        ProviderIdentity::Human {
            human_id: self.owner_human.clone(),
        }
    }

    /// A local owner proof for the owner on this Mac, as the owner's `host.sock` request
    /// issues it, under the key this runtime checks.
    pub(in super::super) fn owner_proof(&self) -> String {
        let now_ms = u64::try_from(self.clock.utc_now().timestamp_millis()).expect("after 1970");
        self.proofs
            .issuer()
            .issue(&self.machine, &OWNER.parse().expect("owner"), now_ms)
            .expect("proof")
    }

    /// The router root a live session's working directory sits in.
    pub(in super::super) fn work_directory(&self) -> &Path {
        &self.router_root
    }

    pub(in super::super) fn collaboration_directory(&self) -> &Path {
        &self.collaboration
    }

    /// Stops the runtime and starts it again over the same roots.
    pub(in super::super) async fn restart(&mut self) {
        self.stop().await;
        self.start_runtime().await;
    }

    pub(in super::super) async fn stop(&mut self) {
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown().await.expect("runtime stops");
        }
    }

    /// The session endpoint reached as through Tailscale Serve: at the address the Host gave
    /// the Serve stand-in, which is not the local listener's, under the tailnet authority
    /// Serve forwards.
    pub(in super::super) fn tailnet_reader(&self) -> DirectReader {
        let authority = format!("{TAILNET_NODE}:{TEST_TAILSCALE_HTTPS_PORT}");
        let served: serde_json::Value =
            serde_json::from_slice(&std::fs::read(self.serve_state()).expect("Serve state"))
                .expect("Serve state JSON");
        let backend =
            served["Foreground"]["fixture-serve"]["Web"][&authority]["Handlers"]["/"]["Proxy"]
                .as_str()
                .expect("the backend Serve forwards to");
        assert_ne!(
            backend,
            format!("http://{}", self.mcp_bind),
            "Serve must not forward to the listener local chats are believed on"
        );
        DirectReader::through_proxy(format!("{backend}/mcp/session"), &authority)
    }

    /// Where the Serve stand-in records what it serves.
    pub(super) fn serve_state(&self) -> PathBuf {
        self.root.path().join(SERVE_STATE_FILE)
    }

    /// `extra` more workspaces this Mac serves with the owner a member of each, so the owner's
    /// ticket names `extra + 1` workspaces.
    pub(in super::super) async fn give_owner_workspaces(&self, extra: u16) {
        let organization = self
            .central
            .host
            .central(&self.central.organization_id)
            .await
            .expect("organization");
        for index in 1..=extra {
            let workspace = format!("019f0000-0000-7000-8000-0000000c{index:04x}");
            for batch in [
                served_workspace_batch(&workspace, self.machine.as_str()),
                workspace_member_batch(&workspace, OWNER),
            ] {
                let outcome = organization
                    .runtime()
                    .statement_host()
                    .run_batch(batch)
                    .await
                    .expect("workspace batch ran");
                assert!(
                    matches!(outcome, central_storage::BatchOutcome::Applied { .. }),
                    "workspace {workspace} seeded: {outcome:?}"
                );
            }
        }
    }

    /// The owner's Central-issued workspace capability ticket for this Mac.
    pub(in super::super) async fn owner_ticket(&self) -> String {
        self.owner_issued_ticket().await.token
    }

    /// The owner's ticket as Central issued it, with the workspaces it grants.
    pub(in super::super) async fn owner_issued_ticket(
        &self,
    ) -> central_link_protocol::person_link_rpc::IssuedMachineCapabilityTicket {
        let now = self.clock.utc_now().timestamp();
        let mut owner = Person::owner(ORGANIZATION, now).expect("owner");
        owner.second_factor_at = Some(now - 30);
        let issued = issue_machine_capability_ticket(
            &self.central.client().expect("client"),
            &self.central.url(self.central.organization_id.as_str()),
            &owner,
            now,
            self.machine.clone(),
        )
        .await
        .expect("issuance answered");
        match issued {
            central_link_protocol::person_link_rpc::IssueMachineCapabilityTicketResult::Issued {
                ticket,
            } => ticket,
            central_link_protocol::person_link_rpc::IssueMachineCapabilityTicketResult::Refused {
                reason,
            } => panic!("the owner's ticket was refused: {reason:?}"),
        }
    }

    /// The read address of session `session_id` on this Mac.
    pub(in super::super) fn address_of(&self, session_id: &str) -> SessionReadAddress {
        SessionReadAddress {
            machine_id: self.machine.clone(),
            session_id: session_id.parse().expect("session id"),
            attachment_generation: AttachmentGeneration::INITIAL,
        }
    }

    /// The seeded session's read address.
    pub(in super::super) fn address(&self) -> SessionReadAddress {
        self.address_of(SEEDED_SESSION)
    }

    pub(in super::super) async fn inspect(&self, credential: Option<&str>) -> ReadAnswer {
        let request = InspectRequest {
            side_lease_id: None,
            address: self.address(),
            read_version: ReadContractVersion::SERVED,
        };
        self.reader
            .call(
                "session_read_inspect",
                &serde_json::to_value(request).expect("inspect request"),
                credential,
            )
            .await
            .expect("inspect exchange")
    }

    pub(super) async fn wait_for_ticket_feed(&self) {
        self.ticket_ready
            .clone()
            .wait_for(|ready| *ready)
            .await
            .expect("ticket authority feed reached Ready");
    }

    pub(in super::super) async fn inspect_when_ready(&self, credential: &str) -> ReadAnswer {
        self.wait_for_ticket_feed().await;
        let answer = self.inspect(Some(credential)).await;
        assert_ne!(answer.structured()["ending"]["kind"], "unavailable");
        answer
    }
}

impl V10Stack {
    pub(in super::super) async fn owner_read_only_ticket(&self) -> String {
        self.central
            .read_only_ticket_for_test(OWNER, self.machine.as_str(), SESSION_WORKSPACE)
            .await
            .expect("read-only grant for the enrolled machine")
    }
}
