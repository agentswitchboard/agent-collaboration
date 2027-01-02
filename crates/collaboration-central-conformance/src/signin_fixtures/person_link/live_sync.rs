//! Real person and machine links, shared by the native and Worker integration suites.
pub mod boards_inbox_workspaces;
pub mod membership_inbox_visibility;
pub mod session_expiry;
mod workspaces_governance;

use super::super::{NOW_SECONDS, fresh_request_id, machine_token};
use super::{
    LinkRoute, PersonLinkEdgeHost, REVISIONS, client_claims,
    create_workspace::{create, expect_created},
    dial,
    edge_host::install_owner_floors,
    expect_http, expect_pong, expect_reconnect,
    machine_management_fixture::{
        FIRST_MACHINE, SECOND_MACHINE, WORKSPACE_NAME, applied, enroll, expect_list, manager,
        set_call,
    },
    machine_revocation::revoke,
    person_revision, read, refused_upgrade, sign_bearer,
};
use crate::ConformanceResult as Result;
use futures_util::SinkExt;
use reqwest_websocket::{Message, WebSocket};
use serde_json::{Value, json};
use std::time::Duration;

async fn setup(host: &impl PersonLinkEdgeHost) -> Result<()> {
    host.stamp_organization().await?;
    install_owner_floors(host).await
}

async fn web(host: &impl PersonLinkEdgeHost, view: bool, session: i64) -> Result<WebSocket> {
    let mut person = manager(host.organization())?;
    if !view {
        person.permissions.retain(|p| p != "organization:view");
    }
    let token = super::person_link_bearer(&person, NOW_SECONDS, 3600, session)?;
    dial(
        host.public_client(),
        &host.person_url(host.organization()),
        &token,
    )
    .await
}

async fn send(socket: &mut WebSocket, value: Value) -> Result<()> {
    socket.send(Message::Text(value.to_string())).await?;
    Ok(())
}

async fn expect(socket: &mut WebSocket, expected: Value) -> Result<()> {
    let Message::Text(text) = read(socket, "live frame").await? else {
        return Err(format!("link closed before {expected}").into());
    };
    assert_eq!(serde_json::from_str::<Value>(&text)?, expected);
    Ok(())
}

pub async fn subscribe(socket: &mut WebSocket, requested: &[&str], granted: &[&str]) -> Result<()> {
    send(
        socket,
        json!({"kind":"subscribeChanges","topics":requested}),
    )
    .await?;
    expect(socket, json!({"kind":"changesSubscribed","topics":granted})).await
}

async fn notice(socket: &mut WebSocket) -> Result<()> {
    expect(
        socket,
        json!({"kind":"centralChanged","topics":["machines"]}),
    )
    .await
}

async fn rejected(socket: &mut WebSocket, topic: &str) -> Result<()> {
    send(socket, json!({"kind":"subscribeChanges","topics":[topic]})).await?;
    let frame = read(socket, "subscription refusal").await?;
    assert!(
        matches!(frame, Message::Close { code, .. } if u16::from(code) == 1008),
        "{frame:?}"
    );
    Ok(())
}

pub async fn permissions_and_machine_changes(host: &impl PersonLinkEdgeHost) -> Result<()> {
    setup(host).await?;
    let org = host.organization();
    let mut writer = web(host, true, 7200).await?;
    let workspace = fresh_request_id(NOW_SECONDS)?;
    expect_created(
        &create(&mut writer, org, &workspace, WORKSPACE_NAME, 1).await?,
        &workspace,
        WORKSPACE_NAME,
    )?;
    let mut observer = web(host, true, 7200).await?;
    let mut restricted = web(host, false, 7200).await?;
    let mut cleared = web(host, true, 7200).await?;
    let both = ["approvals", "machines"];
    subscribe(&mut observer, &["machines", "approvals", "machines"], &both).await?;
    subscribe(&mut restricted, &both, &["approvals"]).await?;
    subscribe(&mut cleared, &both, &both).await?;
    subscribe(&mut cleared, &[], &[]).await?;
    expect_list(&mut observer, org, 2, json!([])).await?;
    subscribe(&mut observer, &both, &both).await?;
    let enrolled = enroll(host, FIRST_MACHINE, &[]).await?;
    notice(&mut observer).await?;
    for (serial, state, changed) in [
        (3, "active", true),
        (4, "active", false),
        (5, "withdrawn", true),
    ] {
        set_call(&mut writer, serial, org, json!({"operationId":fresh_request_id(NOW_SECONDS)?,"machineId":FIRST_MACHINE,"workspaceId":workspace,"state":state}), applied(&workspace, state)).await?;
        if changed {
            notice(&mut observer).await?;
        }
        subscribe(&mut observer, &both, &both).await?;
    }
    let machine = machine_token(
        org,
        FIRST_MACHINE,
        &enrolled.enrollment,
        NOW_SECONDS,
        enrolled.grant_expires_at,
    )?;
    let mut link = dial(
        host.public_client(),
        &LinkRoute::Machine.sibling(&host.person_url(org))?,
        &machine,
    )
    .await?;
    assert!(matches!(
        read(&mut link, "machine welcome").await?,
        Message::Text(_)
    ));
    rejected(&mut link, "machines").await?;
    host.advance(Duration::from_secs(600)).await?;
    let (status, body) = host.post("/internal/machine-token-decisions",
        &json!({"organizationId":org,"enrollmentId":enrolled.enrollment,"clientId":enrolled.enrollment})).await?;
    assert_eq!(status, 200);
    assert_eq!(
        serde_json::from_slice::<Value>(&body)?.get("result"),
        Some(&json!("grant"))
    );
    subscribe(&mut observer, &both, &both).await?;
    let answer = revoke(
        &mut writer,
        org,
        &fresh_request_id(NOW_SECONDS + 600)?,
        &enrolled.enrollment,
        6,
    )
    .await?;
    assert!(matches!(answer, central_link_protocol::person_link_rpc::RevokeOrganizationMachineEnrollmentResult::Revoked {}));
    notice(&mut observer).await?;
    subscribe(&mut restricted, &[], &[]).await?;
    subscribe(&mut cleared, &[], &[]).await?;
    rejected(&mut observer, "unknown").await
}

fn set_gateway_profile(claims: &mut Value) -> Result<()> {
    let fields = claims.as_object_mut().ok_or("expected link claims")?;
    fields.insert("token_profile".into(), json!("person-ws-tui-gateway"));
    fields.insert("target_machine_id".into(), json!(FIRST_MACHINE));
    Ok(())
}

pub async fn deadlines(host: &impl PersonLinkEdgeHost) -> Result<()> {
    setup(host).await?;
    let org = host.organization();
    let person = manager(org)?;
    let url = host.person_url(org);
    for (route, gateway, limit) in [
        (LinkRoute::Web, false, 3660),
        (LinkRoute::Cli, false, 360),
        (LinkRoute::Cli, true, 360),
    ] {
        let token = |seconds| -> Result<String> {
            let mut claims = client_claims(&person, route, NOW_SECONDS, seconds, 7200)?;
            if gateway {
                set_gateway_profile(&mut claims)?;
            }
            sign_bearer(&claims)
        };
        let endpoint = route.sibling(&url)?;
        expect_http(
            refused_upgrade(host.public_client(), &endpoint, &token(limit)?).await?,
            401,
            "overlong snapshot",
        )?;
        if route == LinkRoute::Cli {
            let mut socket = dial(host.public_client(), &endpoint, &token(300)?).await?;
            rejected(&mut socket, "approvals").await?;
        }
    }
    let mut cli = dial(
        host.public_client(),
        &LinkRoute::Cli.sibling(&url)?,
        &super::client_link_bearer(&person, LinkRoute::Cli, NOW_SECONDS, 300, 7200)?,
    )
    .await?;
    let mut claims = client_claims(&person, LinkRoute::Cli, NOW_SECONDS, 300, 7200)?;
    set_gateway_profile(&mut claims)?;
    let mut gateway = dial(
        host.public_client(),
        &LinkRoute::Cli.sibling(&url)?,
        &sign_bearer(&claims)?,
    )
    .await?;
    let mut short = web(host, true, 1200).await?;
    let mut incoming = web(host, true, 7200).await?;
    let mut outgoing = web(host, true, 7200).await?;
    subscribe(&mut outgoing, &["machines"], &["machines"]).await?;
    host.advance(Duration::from_secs(360)).await?;
    super::send_handled_call(&mut cli).await?;
    expect_reconnect(&mut cli, "six-minute CLI").await?;
    super::send_handled_call(&mut gateway).await?;
    expect_reconnect(&mut gateway, "six-minute TUI gateway").await?;
    host.advance(Duration::from_secs(900)).await?;
    super::send_handled_call(&mut short).await?;
    expect_reconnect(&mut short, "expired sign-in session").await?;
    host.advance(Duration::from_secs(2280)).await?;
    enroll_at(host, FIRST_MACHINE, NOW_SECONDS + 3540).await?;
    notice(&mut outgoing).await?;
    host.advance(Duration::from_secs(120)).await?;
    super::send_handled_call(&mut incoming).await?;
    expect_reconnect(&mut incoming, "expired incoming").await?;
    enroll_at(host, SECOND_MACHINE, NOW_SECONDS + 3660).await?;
    expect_reconnect(&mut outgoing, "expired outgoing").await
}

async fn enroll_at(host: &impl PersonLinkEdgeHost, machine: &str, now: i64) -> Result<()> {
    let org = host.organization();
    let (status, body) = host.post("/internal/device-login-decisions",
        &json!({"organizationId":org,"approver":super::OWNER,"permissionChecked":"machine:enroll",
        "requestId":fresh_request_id(now)?,"machineId":machine,"label":"Live machine","allowedWorkspaces":[],
        "approverSecondFactorAt":now-60,"codeExpiresAt":now+600})).await?;
    assert_eq!(status, 200);
    let approved: Value = serde_json::from_slice(&body)?;
    assert_eq!(approved.get("result"), Some(&json!("approved")));
    let id = approved.get("enrollmentId").ok_or("no enrollment ID")?;
    let (status, body) = host
        .post(
            "/internal/machine-token-decisions",
            &json!({"organizationId":org,"enrollmentId":id,"clientId":id}),
        )
        .await?;
    assert_eq!(status, 200);
    assert_eq!(
        serde_json::from_slice::<Value>(&body)?.get("result"),
        Some(&json!("grant"))
    );
    Ok(())
}

pub async fn revision(host: &impl PersonLinkEdgeHost) -> Result<()> {
    setup(host).await?;
    let mut socket = web(host, true, 7200).await?;
    subscribe(&mut socket, &["machines"], &["machines"]).await?;
    host.advance(Duration::from_secs(600)).await?;
    expect_http(
        host.post(REVISIONS, &person_revision(host.organization(), 5))
            .await?,
        200,
        "role revision",
    )?;
    expect_reconnect(&mut socket, "role revision").await
}

pub async fn subscribed_tabs(host: &impl PersonLinkEdgeHost) -> Result<Vec<WebSocket>> {
    setup(host).await?;
    let mut tabs = Vec::new();
    for _ in 0..30 {
        let mut socket = web(host, true, 7200).await?;
        subscribe(
            &mut socket,
            &["approvals", "machines", "boards", "inbox", "workspaces"],
            &["approvals", "machines", "boards", "inbox", "workspaces"],
        )
        .await?;
        expect_pong(&mut socket).await?;
        tabs.push(socket);
    }
    Ok(tabs)
}

pub async fn restored(
    host: &impl PersonLinkEdgeHost,
    evict: impl AsyncFnOnce() -> Result<()>,
) -> Result<()> {
    setup(host).await?;
    let mut socket = web(host, true, 7200).await?;
    subscribe(&mut socket, &["machines"], &["machines"]).await?;
    evict().await?;
    enroll(host, FIRST_MACHINE, &[]).await?;
    notice(&mut socket).await
}

pub async fn quiet_tabs(
    host: &impl PersonLinkEdgeHost,
    activity: impl AsyncFn() -> Result<[usize; 2]>,
) -> Result<()> {
    let mut tabs = subscribed_tabs(host).await?;
    let baseline = activity().await?;
    for socket in &mut tabs {
        expect_pong(socket).await?;
    }
    assert_eq!(activity().await?, baseline, "ping performed storage work");
    host.advance(Duration::from_secs(3600)).await?;
    assert_eq!(
        activity().await?,
        baseline,
        "idle tabs performed storage work"
    );
    for socket in &mut tabs {
        // The expiry close is a barrier. Any unsolicited frame queued during the hour fails it.
        super::send_handled_call(socket).await?;
        expect_reconnect(socket, "first frame after idle hour").await?;
    }
    Ok(())
}

async fn enrolled_workspace(
    host: &impl PersonLinkEdgeHost,
) -> Result<(WebSocket, WebSocket, String)> {
    setup(host).await?;
    let org = host.organization();
    let owner = manager(org)?;
    let mut socket = super::machine_management_fixture::open(host, &owner).await?;
    let workspace = fresh_request_id(NOW_SECONDS)?;
    expect_created(
        &create(&mut socket, org, &workspace, WORKSPACE_NAME, 1).await?,
        &workspace,
        WORKSPACE_NAME,
    )?;

    let enrolled = enroll(host, FIRST_MACHINE, &[&workspace]).await?;
    let token = machine_token(
        org,
        FIRST_MACHINE,
        &enrolled.enrollment,
        NOW_SECONDS,
        enrolled.grant_expires_at,
    )?;
    let mut machine = dial(
        host.public_client(),
        &LinkRoute::Machine.sibling(&host.person_url(org))?,
        &token,
    )
    .await?;
    assert!(matches!(
        read(&mut machine, "machine welcome").await?,
        Message::Text(_)
    ));
    Ok((socket, machine, workspace))
}

async fn raise_session(machine: &mut WebSocket, org: &str, workspace: &str) -> Result<String> {
    use crate::session_link_scenarios::{answer, call};
    use central_link_protocol::session_action_approval_rpc::{
        SessionActionApprovalOp, SessionActionApprovalReply, SessionActionApprovalRpc,
    };
    let organization = org.to_owned().try_into()?;
    let raised = call::<SessionActionApprovalRpc>(
        machine,
        &organization,
        SessionActionApprovalOp::RequestSessionAdmission {
            operation_id: fresh_request_id(NOW_SECONDS)?.parse()?,
            workspace_id: workspace.parse()?,
            agent_session_id: "live-sync-chat".parse()?,
            harness: fleet_identity_protocol::HarnessKind::Codex,
        },
    )
    .await?;
    let SessionActionApprovalReply::Pending { approval } =
        answer::<SessionActionApprovalRpc>(raised, &organization)?
    else {
        return Err("session admission not pending".into());
    };
    Ok(approval.approval_id.to_string())
}

pub async fn busy_socket<Hold: super::HeldCentralTurn>(
    host: &impl PersonLinkEdgeHost,
    arm: impl AsyncFnOnce() -> Result<Hold>,
) -> Result<()> {
    let (mut writer, mut machine, workspace) = enrolled_workspace(host).await?;
    let org = host.organization();
    let mut reader = web(host, true, 7200).await?;
    let both = ["approvals", "machines"];
    subscribe(&mut reader, &both, &both).await?;
    let mut held = arm().await?;
    {
        let read = super::organization_reads::call_reply(
            &mut reader,
            12,
            org,
            "listPersonApprovals",
            json!({"filter":"waiting"}),
        );
        tokio::pin!(read);
        tokio::select! {
            early = &mut read => return Err(format!("approval page returned before hold: {early:?}").into()),
            reached = held.until_held() => reached?,
        }
        let changed = async {
            raise_session(&mut machine, org, &workspace).await?;
            set_call(
                &mut writer,
                13,
                org,
                json!({
                    "operationId":fresh_request_id(NOW_SECONDS)?, "machineId":FIRST_MACHINE,
                    "workspaceId":workspace, "state":"withdrawn"
                }),
                applied(&workspace, "withdrawn"),
            )
            .await?;
            // Same-writer barrier ensures its handler has flushed before the observer can resume.
            subscribe(&mut writer, &[], &[]).await
        }
        .await;
        held.release().await?;
        changed?;
        read.await?;
    }
    expect(&mut reader, json!({"kind":"centralChanged","topics":both})).await
}

pub async fn session_read_expiry(host: &impl PersonLinkEdgeHost) -> Result<()> {
    use super::organization_reads::call_reply;
    let (mut socket, mut machine, workspace) = enrolled_workspace(host).await?;
    let org = host.organization();
    subscribe(&mut socket, &["approvals"], &["approvals"]).await?;
    let approval_id = raise_session(&mut machine, org, &workspace).await?;
    expect(
        &mut socket,
        json!({"kind":"centralChanged","topics":["approvals"]}),
    )
    .await?;
    host.execute("UPDATE durable_action_approvals SET expires_at=created_at WHERE approval_id=? AND state='pending'", &[approval_id.as_str()]).await?;
    let listed = call_reply(&mut socket, 3, org, "personSessionApproval", json!({
        "operation":"listMyMachineSessionApprovals","workspaceId":workspace,"kind":null,"after":null,"limit":10
    })).await?;
    assert_eq!(
        listed.pointer("/approvals/0/approvalId"),
        Some(&json!(approval_id))
    );
    assert_eq!(
        host.rows(
            "SELECT json_array(state) FROM durable_action_approvals WHERE kind='session_admission'"
        )
        .await?,
        [json!(["expired"])]
    );
    // The point read also expires a row, without waking other observers.
    subscribe(&mut socket, &["approvals"], &["approvals"]).await?;
    let second = raise_session(&mut machine, org, &workspace).await?;
    assert_ne!(second, approval_id);
    expect(
        &mut socket,
        json!({"kind":"centralChanged","topics":["approvals"]}),
    )
    .await?;
    host.execute("UPDATE durable_action_approvals SET expires_at=created_at WHERE approval_id=? AND state='pending'", &[second.as_str()]).await?;
    let read = call_reply(
        &mut socket,
        4,
        org,
        "personSessionApproval",
        json!({
            "operation":"readSessionApproval","approvalId":second
        }),
    )
    .await?;
    assert_eq!(read.pointer("/approval/state"), Some(&json!("expired")));
    subscribe(&mut socket, &[], &[]).await
}

/// Hold a real allowance commit while both subscription and first read are in flight.
pub async fn pipelined_machine_read(host: &impl PersonLinkEdgeHost) -> Result<()> {
    use super::HeldCentralTurn;
    setup(host).await?;
    let org = host.organization();
    let mut writer = web(host, true, 7200).await?;
    let workspace = fresh_request_id(NOW_SECONDS)?;
    expect_created(
        &create(&mut writer, org, &workspace, WORKSPACE_NAME, 1).await?,
        &workspace,
        WORKSPACE_NAME,
    )?;
    enroll(host, FIRST_MACHINE, &[]).await?;
    let mut reader = web(host, true, 7200).await?;
    let mut hold = host.hold_after_sign_in_sample().await?;
    let applying = set_call(
        &mut writer,
        2,
        org,
        json!({
            "operationId": fresh_request_id(NOW_SECONDS)?, "machineId":FIRST_MACHINE,
            "workspaceId":workspace,"state":"active"
        }),
        applied(&workspace, "active"),
    );
    let reading = async {
        hold.until_held().await?;
        let correlation = fresh_request_id(NOW_SECONDS)?;
        let sent = async {
            send(&mut reader, json!({"kind":"subscribeChanges","topics":["machines"]})).await?;
            send(&mut reader, json!({"kind":"callCentral","correlationId":correlation,"request":{
                "call":"listOrganizationMachines","envelope":{"target":org,"body":{"operationId":fresh_request_id(NOW_SECONDS)?}}
            }})).await?;
            expect(&mut reader, json!({"kind":"changesSubscribed","topics":["machines"]})).await
        }.await;
        hold.release().await?;
        sent?;
        let mut notified = false;
        loop {
            let Message::Text(text) = read(&mut reader, "pipelined machines").await? else {
                return Err("socket closed during pipelined machines read".into());
            };
            let frame: Value = serde_json::from_str(&text)?;
            if frame == json!({"kind":"centralChanged","topics":["machines"]}) {
                assert!(!notified);
                notified = true;
                continue;
            }
            assert_eq!(frame.get("correlationId"), Some(&json!(correlation)));
            let row = frame
                .pointer("/result/reply/envelope/body/machines/0")
                .ok_or("missing machine")?;
            assert_eq!(row.get("machineId"), Some(&json!(FIRST_MACHINE)));
            if !notified
                && row.pointer("/allowedWorkspaces/0/workspaceId") != Some(&json!(workspace))
            {
                notice(&mut reader).await?;
            }
            return Ok::<(), Box<dyn std::error::Error + Send + Sync>>(());
        }
    };
    let (applied, observed) = tokio::join!(applying, reading);
    applied?;
    observed?;
    Ok(())
}

pub async fn worker_broadcast_skips_unsubscribed_links(
    host: &impl PersonLinkEdgeHost,
) -> Result<()> {
    setup(host).await?;
    let mut subscribed = web(host, true, 60).await?;
    let mut cleared = web(host, true, 60).await?;
    let mut legacy = web(host, true, 60).await?;
    subscribe(&mut subscribed, &["machines"], &["machines"]).await?;
    subscribe(&mut cleared, &["machines"], &["machines"]).await?;
    subscribe(&mut cleared, &[], &[]).await?;
    host.advance(Duration::from_secs(61)).await?;
    enroll(host, FIRST_MACHINE, &[]).await?;
    expect_reconnect(&mut subscribed, "expired subscriber at fanout").await?;
    for idle in [&mut cleared, &mut legacy] {
        // Workerd auto-responds without entering the application expiry check.
        expect_pong(idle).await?;
        super::send_handled_call(idle).await?;
        expect_reconnect(idle, "expired unsubscribed link on its next request").await?;
    }
    Ok(())
}
