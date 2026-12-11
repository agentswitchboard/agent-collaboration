use collaboration_contracts::McpAuthenticatedCaller;
use switchboard_session_ports::test_support::{
    drive_grant, local_owner_reader, workspace_ticket_reader,
};
use switchboard_session_ports::{TicketAuthorityFloors, WorkspaceSessionPermission};

use super::*;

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
