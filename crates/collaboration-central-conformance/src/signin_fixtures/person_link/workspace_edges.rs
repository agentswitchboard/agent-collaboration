//! Person-link workspace calls at their refusal and ordering edges: a list by
//! a person who may not view the organization, a list over a corrupt stored
//! directory row, and a create that keeps the organization turn while a floor
//! revision waits behind it.

use super::super::{MEMBER, MEMBER_SUBJECT, NOW_SECONDS, Person, fresh_request_id};
use super::create_workspace::{create, expect_created};
use super::edge_host::{HeldCentralTurn, PersonLinkEdgeHost, install_owner_floors};
use super::organization_reads::{answered, call_reply, expect_call};
use super::{claims, dial, expect_reconnect, person_link_bearer, sign_bearer};
use crate::ConformanceResult as Result;
use reqwest_websocket::WebSocket;
use serde_json::{Value, json};
use std::time::Duration;

const REVISIONS: &str = "/internal/organization-authorization-revisions";
const LIST_CALL: &str = "listOrganizationWorkspaces";
const WORKSPACE_NAME: &str = "Person-link edge workspace";

/// One reason a person-link workspace list is refused rather than answered.
#[derive(Clone, Copy, Debug)]
pub enum WorkspaceListRefusalCase {
    /// The person's permissions omit `organization:view`.
    WithoutViewPermission,
    /// A stored directory row holds a state no workspace can have.
    CorruptDirectoryRow,
}

/// The owner's list answers the stored workspace first; then the case's list
/// omits damaged rows while lookup and permission checks remain strict.
pub async fn check_workspace_list_refusal(
    host: &impl PersonLinkEdgeHost,
    case: WorkspaceListRefusalCase,
) -> Result<()> {
    host.stamp_organization().await?;
    install_owner_floors(host).await?;
    let organization = host.organization();
    let url = host.person_url(organization);
    let owner = Person::owner(organization, NOW_SECONDS)?;
    let mut socket = dial(
        host.public_client(),
        &url,
        &person_link_bearer(&owner, NOW_SECONDS, 100, 140)?,
    )
    .await?;
    let workspace = fresh_request_id(NOW_SECONDS)?;
    expect_created(
        &create(&mut socket, organization, &workspace, WORKSPACE_NAME, 1).await?,
        &workspace,
        WORKSPACE_NAME,
    )?;
    // The creator is the workspace's first manager.
    let page = json!({"workspaces":[{"workspace":{
        "workspaceId":workspace,"name":WORKSPACE_NAME,"description":"","state":"active",
    },"callerMembership":"activeManager"}],"next":null});
    expect_call(
        &mut socket,
        2,
        organization,
        LIST_CALL,
        list_request(None, 100)?,
        answered(organization, LIST_CALL, page.clone()),
    )
    .await?;
    let refusal = match case {
        WorkspaceListRefusalCase::WithoutViewPermission => {
            let mut denied = Person::owner(organization, NOW_SECONDS)?;
            denied
                .permissions
                .retain(|permission| permission != "organization:view");
            socket = dial(
                host.public_client(),
                &url,
                &person_link_bearer(&denied, NOW_SECONDS, 100, 140)?,
            )
            .await?;
            "wrongTarget"
        }
        WorkspaceListRefusalCase::CorruptDirectoryRow => {
            let damaged = fresh_request_id(NOW_SECONDS)?;
            expect_created(
                &create(&mut socket, organization, &damaged, "Damaged", 3).await?,
                &damaged,
                "Damaged",
            )?;
            host.execute(
                "UPDATE directory_workspaces SET state='unrecognized' WHERE workspace_id=?",
                &[&damaged],
            )
            .await?;
            expect_call(
                &mut socket,
                4,
                organization,
                LIST_CALL,
                list_request(None, 100)?,
                answered(organization, LIST_CALL, page),
            )
            .await?;
            return expect_call(
                &mut socket,
                5,
                organization,
                "lookupOrganizationWorkspace",
                json!({"workspaceId":damaged}),
                json!({"kind":"refused","reason":{"kind":"centralFault"}}),
            )
            .await;
        }
    };
    expect_call(
        &mut socket,
        3,
        organization,
        LIST_CALL,
        list_request(None, 100)?,
        json!({"kind":"refused","reason":{"kind":refusal}}),
    )
    .await
}

/// One answered list page of `limit` rows after `after` on an open person link.
pub async fn list_workspace_page(
    socket: &mut WebSocket,
    organization: &str,
    after: Option<&str>,
    limit: u16,
    serial: u16,
) -> Result<Value> {
    call_reply(
        socket,
        serial,
        organization,
        LIST_CALL,
        list_request(after, limit)?,
    )
    .await
}

fn list_request(after: Option<&str>, limit: u16) -> Result<Value> {
    Ok(json!({"operationId":fresh_request_id(NOW_SECONDS)?,"after":after,"limit":limit}))
}

/// The owner's create samples its applying time and is held inside the
/// organization turn. A member's floor revision posted meanwhile waits for
/// that turn rather than crossing it. The clock then passes the owner's
/// snapshot deadline before release: the create still commits at its sampled
/// time, the revision applies after it at the later time, and both take effect.
pub async fn check_held_create_serializes_floor_revision(
    host: &impl PersonLinkEdgeHost,
) -> Result<()> {
    host.stamp_organization().await?;
    install_owner_floors(host).await?;
    let organization = host.organization();
    let url = host.person_url(organization);
    let member_floor = |revision: i64, state: &str| {
        json!({"kind":"person","organizationId":organization,"personId":MEMBER,
            "subjectId":MEMBER_SUBJECT,"revision":revision,"state":state})
    };
    expect_status(host.post(REVISIONS, &member_floor(1, "active")).await?, 200)?;
    let owner = Person::owner(organization, NOW_SECONDS)?;
    // The owner's snapshot ends 30 seconds in; the hold outlasts it.
    let mut socket = dial(
        host.public_client(),
        &url,
        &sign_bearer(&claims(&owner, NOW_SECONDS, 30, 60)?)?,
    )
    .await?;
    let workspace = fresh_request_id(NOW_SECONDS)?;
    let mut held = host.hold_after_sign_in_sample().await?;
    let created = create(&mut socket, organization, &workspace, WORKSPACE_NAME, 1);
    let contended = async {
        held.until_held().await?;
        let revocation = member_floor(2, "inactive");
        let revision = host.post(REVISIONS, &revocation);
        tokio::pin!(revision);
        tokio::select! {
            waiting = host.until_central_waiting(1) => waiting?,
            crossed = &mut revision => {
                // Release first so the create can answer and this failure is the one reported.
                held.release().await?;
                return Err(format!(
                    "the floor revision crossed the held create's turn: {:?}",
                    crossed.map(|reply| reply.0)
                )
                .into());
            }
        }
        host.advance(Duration::from_secs(31)).await?;
        held.release().await?;
        revision.await
    };
    let (created, revision) = tokio::join!(created, contended);
    expect_status(revision?, 200)?;
    expect_created(&created?, &workspace, WORKSPACE_NAME)?;

    let sampled = NOW_SECONDS * 1000;
    let created_at = host
        .rows("SELECT json_array(created_at,updated_at) FROM signin_change_records WHERE kind='workspaceCreated'")
        .await?;
    if created_at != vec![json!([sampled, sampled])] {
        return Err(
            format!("the held create did not commit at its sampled time: {created_at:?}").into(),
        );
    }
    let floors = host
        .rows("SELECT json_array(person_id,minimum_revision,state,updated_at) FROM signin_person_authorization_floors ORDER BY person_id")
        .await?;
    if !floors
        .iter()
        .any(|floor| *floor == json!([MEMBER, 2, "inactive", sampled + 31_000]))
    {
        return Err(
            format!("the waiting revision did not apply after the create: {floors:?}").into(),
        );
    }
    send_list(&mut socket, organization, 2).await?;
    expect_reconnect(&mut socket, "a call after the held snapshot ended").await?;
    let mut member = Person::member(organization, NOW_SECONDS + 31)?;
    member.revision = 2;
    let refused = super::refused_upgrade(
        host.public_client(),
        &url,
        &person_link_bearer(&member, NOW_SECONDS + 31, 100, 140)?,
    )
    .await?;
    expect_status(refused, 401)
}

async fn send_list(socket: &mut WebSocket, organization: &str, serial: u16) -> Result<()> {
    use futures_util::SinkExt;
    let frame = json!({"kind":"callCentral","correlationId":super::correlation(serial)?,"request":{
        "call":LIST_CALL,"envelope":{"target":organization,"body":list_request(None, 1)?}
    }});
    socket
        .send(reqwest_websocket::Message::Text(frame.to_string()))
        .await?;
    Ok(())
}

fn expect_status((status, _): (u16, Vec<u8>), expected: u16) -> Result<()> {
    if status != expected {
        return Err(format!("expected HTTP {expected}, got {status}").into());
    }
    Ok(())
}
