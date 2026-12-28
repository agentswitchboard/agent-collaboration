//! Native fork refusal through the joined command service.
use super::*;

impl Case<'_> {
    pub(super) async fn native(&self) {
        let directory = self.directory;
        let supervisor = self.supervisor;
        let writer = self.writer;
        let mut request = (self.command)(fork());
        use collaboration_protocol::{
            ConversationCreateRequest, OperationId, ProviderRequestedSettings,
        };
        use switchboard_session_calls::{CommandEnding, CommandRefusalCode};
        use switchboard_session_ports::SessionCommandPort;
        use switchboard_session_read_service::ReadSessionDirectory;
        use switchboard_session_registration::{
            OperatorWorkspaceSelection, ProviderStartAuthority,
        };
        let mut record = directory
            .saved_session(&request.address.session_id)
            .await
            .unwrap();
        let id: workspace_ids::SessionId = "native-parent".parse().unwrap();
        record.target.endpoint.endpoint_id = "codex-local".to_string().try_into().unwrap();
        record.target.session_id = id.as_str().to_string().try_into().unwrap();
        record.resume.requested_mode = Some("auto".into());
        let target = record.target.clone();
        {
            use switchboard_session_command_service::CommandAgentPort;
            let native = switchboard_session_log::SessionLogKey::for_hub_session(
                &String::from(target.endpoint.service_id.clone()),
                "codex-local",
                id.as_str(),
            );
            let view = self
                .adapter
                .capabilities_for_client(&native, true, true, true)
                .await
                .unwrap();
            assert!(view.working_directory.is_none());
            assert_eq!(
                view.agent_program,
                switchboard_session_payloads::session_client::AgentProgram::Codex
            );
            assert_eq!(
                self.adapter.working_directory(&native).await,
                switchboard_session_command_service::SessionFolder::Missing
            );
            use switchboard_session_payloads::session_client::{ActionAvailability, ActionReason};
            for (driver, owner, reason) in [
                (false, true, ActionReason::NotDriver),
                (true, false, ActionReason::NotOwner),
            ] {
                let view = self
                    .adapter
                    .capabilities_for_client(&native, driver, owner, true)
                    .await
                    .unwrap();
                for action in [view.can.change_settings, view.can.find_files, view.can.fork] {
                    assert_eq!(action, ActionAvailability::No(reason));
                }
            }
        }
        let start = ConversationCreateRequest {
            session_kind: None,
            operation_id: OperationId::generate(),
            endpoint: target.endpoint.clone(),
            generation: None,
            working_directory: record.working_directory.clone(),
            created_by: record.created_by.clone(),
            approver: record.approver.clone(),
            requested_policy: record.requested_policy.clone(),
            settings: Some(ProviderRequestedSettings {
                mode: Some("auto".into()),
                ..Default::default()
            }),
            work_roots: Vec::new(),
            target_machine_id: None,
            full_access_approval_id: None,
        };
        let workspace = super::super::SESSION_WORKSPACE
            .parse::<workspace_ids::WorkspaceId>()
            .unwrap();
        let registrar = supervisor.registration_slot();
        let registrar = registrar.get().unwrap();
        let admitted = registrar
            .admit_fixture_start(
                start,
                ProviderStartAuthority::Operator {
                    workspace: OperatorWorkspaceSelection::Named(workspace.clone()),
                },
            )
            .unwrap();
        let (_, registration) = registrar.prepare_start(admitted).await.unwrap();
        registration
            .with_record(move |_, _| record)
            .register_opening(target.clone(), &tokio_util::sync::CancellationToken::new())
            .await
            .unwrap();
        let key = directory.locate(&id).await.unwrap().log_key;
        let central = registrar
            .registered_central_session_id(&target)
            .await
            .unwrap()
            .unwrap();
        writer
            .ensure_session(&switchboard_session_log::SessionLogSessionInput {
                session_key: key.clone(),
                agent_kind: None,
                agent_session_id: Some(id.to_string()),
            })
            .await
            .unwrap();
        writer
            .bind_registration(&key, &central, Some(&workspace))
            .await
            .unwrap();

        request.address.session_id = id;
        let result = self
            .service
            .submit_command(self.driver, request.clone())
            .await;
        assert!(matches!(
            result,
            CommandResponse::Answered {
                ending: CommandEnding::Refused {
                    reason: CommandRefusalCode::ForkUnsupported,
                    ..
                },
                ..
            }
        ));
        let rows = writer
            .request_events(&key, request.request_id.as_str())
            .await
            .unwrap();
        assert_eq!(rows.len(), 1);
        assert!(matches!(
            rows[0].record.payload,
            switchboard_session_log::SessionLogEventPayload::Command {
                command: switchboard_session_log::CommandEvent::Refused { .. }
            }
        ));
    }
}
