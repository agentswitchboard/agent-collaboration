use collaboration_contracts::McpAuthenticatedCaller;
use switchboard_session_ports::test_support::{
    drive_grant, local_owner_reader, workspace_ticket_reader,
};
use switchboard_session_ports::{TicketAuthorityFloors, WorkspaceSessionPermission};

use super::{
    Arc, CommandCall, CommandRequest, EndedBeforeLookup, ReadCaller, RequestId, SessionCommandTool,
    VerifiedHttpCaller, VerifiedReadPrincipal, answer_command, command_principal,
    command_tool_catalog,
};

const PERSON: &str = "019f0000-0000-7000-8000-00000000d001";
const WORKSPACE: &str = "019f0000-0000-7000-8000-00000000d002";

fn drive_ticket() -> VerifiedReadPrincipal {
    workspace_ticket_reader(
        PERSON.parse().expect("person"),
        TicketAuthorityFloors {
            organization_revision: 1,
            person_revision: 1,
        },
        vec![drive_grant(WORKSPACE.parse().expect("workspace"), 1, 1)],
    )
    .expect("ticket reader")
}

/// Every admitted read credential reaches the command owner as itself, drive grant intact, so
/// the command owner, not this layer, decides what it may do.
#[test]
fn an_admitted_read_credential_acts_as_its_own_principal() {
    let ticket = drive_ticket();
    let owner = local_owner_reader(PERSON.parse().expect("person")).expect("owner");
    for (caller, expected) in [
        (ReadCaller::PersonReadTicket(ticket.clone()), &ticket),
        (ReadCaller::LocalOwnerOnly(owner.clone()), &owner),
        (
            ReadCaller::LocalOwnerWithWorkspaceTicket(ticket.clone()),
            &ticket,
        ),
    ] {
        let principal = command_principal(Some(&VerifiedHttpCaller::Reader(caller.clone())))
            .unwrap_or_else(|_| panic!("{caller:?} was not admitted"));
        assert_eq!(principal.person_id(), expected.person_id(), "{caller:?}");
        assert_eq!(principal.reach(), expected.reach(), "{caller:?}");
    }
    let driving = command_principal(Some(&VerifiedHttpCaller::Reader(
        ReadCaller::PersonReadTicket(ticket),
    )))
    .unwrap_or_else(|_| panic!("ticket refused"));
    let grants = driving.workspace_ticket().expect("ticket").grants();
    assert!(
        grants[0]
            .permissions
            .contains(&WorkspaceSessionPermission::DriveSessions)
    );
}

/// No credential, an agent's session (verified or not) and a refused credential never reach the
/// command owner; a ticket the authority cannot check now is unavailable, not refused.
#[test]
fn an_agent_or_refused_caller_never_reaches_the_command_owner() {
    for caller in [
        None,
        Some(VerifiedHttpCaller::Agent(McpAuthenticatedCaller::Unproven)),
        Some(VerifiedHttpCaller::Reader(ReadCaller::Refused)),
    ] {
        assert!(
            matches!(
                command_principal(caller.as_ref()),
                Err(EndedBeforeLookup::Refused)
            ),
            "{caller:?}"
        );
    }
    assert!(matches!(
        command_principal(Some(&VerifiedHttpCaller::Reader(
            ReadCaller::AuthorityUnavailable
        ))),
        Err(EndedBeforeLookup::Unavailable)
    ));
}

#[test]
fn every_command_tool_is_named_once_and_listed_with_object_schemas() {
    let catalog = command_tool_catalog();
    assert_eq!(catalog.len(), SessionCommandTool::ALL.len());
    assert_eq!(catalog.len(), 18);
    for (tool, listed) in SessionCommandTool::ALL.into_iter().zip(&catalog) {
        assert_eq!(SessionCommandTool::named(tool.name()), Some(tool));
        assert_eq!(listed.name, tool.name());
        assert_eq!(
            listed
                .output_schema
                .as_ref()
                .and_then(|schema| schema.get("type")),
            Some(&serde_json::json!("object")),
            "{}",
            tool.name()
        );
    }
    assert_eq!(SessionCommandTool::named("session_read_page"), None);
}

#[path = "../../tests/support/command_owner_fixture.rs"]
mod command_owner_fixture;

/// Verifier F1: the dispatcher hands the principal it admitted to the command owner as it is. A
/// workspace ticket principal holding `drive_sessions` for the session's workspace, under the
/// key, feed session and fences the gate is ready with, renames a real session through the real
/// command owner, log and release gate. Dropping the grant or the principal is the refusal.
#[tokio::test]
async fn a_drive_granted_ticket_reaches_the_command_owner_as_itself_and_renames_the_session() {
    use crate::read_ticket_fixture::{MACHINE, NOW_MS, OWNER, ReadTicketFixture, v7, workspace};
    use switchboard_session_ports::test_support::{bound_workspace_ticket_reader, ticket_binding};

    let feed = ReadTicketFixture::synced(2);
    let folder = tempfile::tempdir().expect("tempdir");
    let session = switchboard_session_read_service::test_support::OneSessionReader::open_bound_to(
        folder.path(),
        MACHINE.parse().expect("machine"),
        Some(&workspace(2).parse().expect("workspace")),
        Arc::clone(feed.gate.gate()),
        feed.clock.clone(),
        switchboard_session_read_service::ReadLimits::default(),
    )
    .await
    .expect("session log");
    let central = Arc::new(command_owner_fixture::CentralTitles::default());
    let commands = command_owner_fixture::command_owner(&session, &feed, Arc::clone(&central));
    let principal = bound_workspace_ticket_reader(
        OWNER.parse().expect("owner"),
        TicketAuthorityFloors {
            organization_revision: 1,
            person_revision: 1,
        },
        ticket_binding(
            v7(0xc006).parse().expect("kid"),
            NOW_MS + 299_000,
            v7(0xc008).parse().expect("feed epoch"),
        ),
        vec![drive_grant(workspace(2).parse().expect("workspace"), 1, 1)],
    )
    .expect("drive principal");
    let rename = CommandRequest {
        side_lease_id: None,
        address: session.address().clone(),
        read_version: switchboard_session_calls::ReadContractVersion::SERVED,
        request_id: v7(0x5301).parse().expect("request id"),
        display_alias: None,
        sender_sequence: None,
        expires_at_ms: NOW_MS + 60_000,
        action: switchboard_session_calls::CommandAction::RenameSession {
            title: "driven by ticket".to_owned(),
        },
    };
    let call = CommandCall {
        id: RequestId::Number(11),
        tool: SessionCommandTool::Submit,
        arguments: serde_json::to_value(rename).expect("command request"),
    };

    let response = answer_command(
        &commands,
        &MACHINE.parse().expect("machine"),
        call,
        Some(&VerifiedHttpCaller::Reader(ReadCaller::PersonReadTicket(
            principal,
        ))),
    )
    .await;

    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    let message: serde_json::Value = serde_json::from_slice(&body).expect("JSON-RPC");
    let reply = &message["result"]["structuredContent"];
    assert_eq!(message["id"], 11, "{message}");
    assert_eq!(reply["kind"], "answered", "{message}");
    assert_eq!(reply["ending"]["kind"], "renamed", "{message}");
    assert_eq!(reply["ending"]["title"], "driven by ticket", "{message}");
    assert_eq!(central.published(), vec!["driven by ticket".to_owned()]);
}
