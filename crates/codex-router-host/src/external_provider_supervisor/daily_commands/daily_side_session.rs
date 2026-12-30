use super::{Action, Case, CommandResponse, Scenario, SessionCommandPort, run};
use central_storage::{SqlValue, Statement};
use switchboard_session_calls::{
    ReadContractVersion,
    session_client::ClientReply,
    side_fork::{
        SideDisposeRefusalReason, SideDisposeReply, SideDisposeRequest, SideForkRefusalReason,
        SideForkReply, SideForkRequest, SideKeepReply, SideKeepRequest, SideSessionState,
        SideStatusReply, SideStatusRequest,
    },
};
use switchboard_session_command_service::{SideAnswer, SideOperation};

#[tokio::test]
async fn side_keeps_same_address_and_refuses_later_disposal() {
    Box::pin(run(Scenario::SideKeep)).await;
}

#[tokio::test]
async fn side_dispose_is_idempotent_and_rejects_wrong_lease() {
    Box::pin(run(Scenario::SideDispose)).await;
}

async fn hidden(case: &Case<'_>) -> bool {
    let rows=case.central.host.central(&case.central.organization_id).await.unwrap().runtime().statement_host().read(Statement{
        sql:"SELECT is_ephemeral FROM actor_machine_sessions WHERE current_agent_session_id='child-session'",
        args:vec![]
    }).await.unwrap().rows;
    assert_eq!(rows.len(), 1);
    rows[0][0] == SqlValue::Integer(1.try_into().unwrap())
}

pub(super) async fn check(case: &Case<'_>, keep: bool) {
    let version = ReadContractVersion::V2;
    let base = (case.command)(Action::CloseSession);
    let open = SideForkRequest {
        address: base.address.clone(),
        read_version: version,
        request_id: base.request_id.clone(),
    };
    let call = async |operation| case.service.side_session(case.driver, operation).await;
    let first = call(SideOperation::Fork(open.clone())).await;
    let ClientReply::Answer(SideAnswer::Fork(SideForkReply::Opened {
        child,
        lease_id,
        expires_in_seconds: 600,
        ..
    })) = first.reply()
    else {
        panic!(
            "expected open, got {}",
            serde_json::to_string(first.reply()).unwrap()
        )
    };
    let next = || case.writer.mint_event_id().as_str().parse().unwrap();
    assert_eq!(child.session_id.as_str(), "child-session");
    assert!(hidden(case).await);
    let replay = call(SideOperation::Fork(open.clone())).await;
    assert_eq!(
        serde_json::to_value(replay.reply()).unwrap(),
        serde_json::to_value(first.reply()).unwrap()
    );
    let mut command = (case.command)(Action::CompactSession);
    command.address = child.clone();
    assert!(matches!(
        case.service
            .submit_command(case.driver, command.clone())
            .await,
        CommandResponse::Refused
    ));
    command.side_lease_id = Some(lease_id.clone());
    for action in [
        Action::ArchiveSession,
        Action::ForkSession { cut_item_id: None },
    ] {
        command.action = action;
        assert!(matches!(
            case.service
                .submit_command(case.driver, command.clone())
                .await,
            CommandResponse::Refused
        ));
    }
    let nested = call(SideOperation::Fork(SideForkRequest {
        address: child.clone(),
        read_version: version,
        request_id: next(),
    }))
    .await;
    assert!(matches!(
        nested.reply(),
        ClientReply::Answer(SideAnswer::Fork(SideForkReply::Refused {
            reason: SideForkRefusalReason::ParentIsEphemeral
        }))
    ));
    let dispose = |lease| {
        SideOperation::Dispose(SideDisposeRequest {
            read_version: version,
            child: child.clone(),
            lease_id: lease,
            request_id: next(),
        })
    };
    assert!(matches!(
        call(dispose(base.request_id.as_str().parse().unwrap()))
            .await
            .reply(),
        ClientReply::Answer(SideAnswer::Dispose(SideDisposeReply::Refused {
            reason: SideDisposeRefusalReason::WrongLease
        }))
    ));
    if keep {
        use switchboard_session_calls::{CommandEnding, PromptPart, PromptSettings};
        let saved = case
            .directory
            .saved_session(&child.session_id)
            .await
            .unwrap();
        assert_eq!(saved.resume.requested_mode.as_deref(), Some("plan"));
        let mut prompt = (case.command)(Action::AutoPrompt {
            parts: vec![PromptPart::Text {
                text: "private".into(),
            }],
            settings: PromptSettings::unchanged(),
        });
        prompt.address = child.clone();
        prompt.side_lease_id = Some(lease_id.clone());
        let result = case.service.submit_command(case.driver, prompt).await;
        assert!(
            matches!(
                result,
                CommandResponse::Answered {
                    ending: CommandEnding::Started { .. },
                    ..
                }
            ),
            "{result:?}"
        );
        assert!(hidden(case).await);
        let request = SideKeepRequest {
            read_version: version,
            child: child.clone(),
            lease_id: lease_id.clone(),
            request_id: next(),
        };
        for _ in 0..2 {
            assert!(
                matches!(call(SideOperation::Keep(request.clone())).await.reply(),ClientReply::Answer(SideAnswer::Keep(SideKeepReply::Kept{session})) if session==child)
            );
        }
        assert!(!hidden(case).await);
        assert!(matches!(
            call(dispose(lease_id.clone())).await.reply(),
            ClientReply::Answer(SideAnswer::Dispose(SideDisposeReply::Refused {
                reason: SideDisposeRefusalReason::Kept
            }))
        ));
    } else {
        for _ in 0..2 {
            assert!(matches!(
                call(dispose(lease_id.clone())).await.reply(),
                ClientReply::Answer(SideAnswer::Dispose(SideDisposeReply::Disposed {}))
            ));
        }
    }
    let status = call(SideOperation::Status(SideStatusRequest {
        read_version: version,
        address: base.address,
        request_id: base.request_id,
    }))
    .await;
    let expected = if keep {
        SideSessionState::Kept
    } else {
        SideSessionState::Disposed
    };
    assert!(
        matches!(status.reply(),ClientReply::Answer(SideAnswer::Status(SideStatusReply::ForkOpened{state,..})) if *state==expected)
    );
}
