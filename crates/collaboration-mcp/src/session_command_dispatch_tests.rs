//! The command tools' dispatch boundary (`mac-cutover/DEL-16`, Verifier F1): a workspace ticket
//! principal that holds `drive_sessions` for the session's workspace reaches the Router's real
//! command owner as itself. Sign-in admits real tickets to read only today, so this principal is
//! minted through the ports' test support under the feed the rig's gate is ready with; the
//! command owner, its session log and its release gate are the real ones.

use std::sync::Arc;

use switchboard_session_ports::TicketAuthorityFloors;
use switchboard_session_ports::test_support::{
    bound_workspace_ticket_reader, drive_grant, ticket_binding,
};
use switchboard_session_read_service::ReadLimits;

use super::super::rig::ReadRig;
use super::{CentralTitles, command_owner, rename};
use crate::mcp_server::{CommandCall, SessionCommandTool, answer_command};
use crate::read_ticket_fixture::{MACHINE, NOW_MS, OWNER, ReadTicketFixture, v7, workspace};
use crate::session_read_admission::{ReadCaller, VerifiedHttpCaller};

/// The rig's session is bound to workspace 2; the principal may read and drive it, under the
/// same key, feed session and fences the rig's synced feed admitted.
fn drive_ticket_caller() -> VerifiedHttpCaller {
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
    VerifiedHttpCaller::Reader(ReadCaller::PersonReadTicket(principal))
}

#[tokio::test]
async fn a_drive_granted_ticket_reaches_the_command_owner_as_itself_and_renames_the_session() {
    let rig = ReadRig::open_serving(
        ReadTicketFixture::synced(2),
        None,
        ReadLimits::default(),
        Some(2),
        None,
        |_, _| None,
    )
    .await;
    let central = Arc::new(CentralTitles::default());
    let commands = command_owner(&rig.session, &rig.feed, Arc::clone(&central));
    let call = CommandCall {
        id: rmcp::model::RequestId::Number(11),
        tool: SessionCommandTool::Submit,
        arguments: rename(&rig, 0x5301, "driven by ticket"),
    };

    let response = answer_command(
        &commands,
        &MACHINE.parse().expect("machine"),
        call,
        Some(&drive_ticket_caller()),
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
