//! Live-sync notices for `boards` and `inbox` (`DEL-LS-2`, `R1`/`R2`/`R7`),
//! plus shared helpers reused by `workspaces_governance`.
pub use super::workspaces_governance::workspaces_and_governance;

use super::super::super::{
    NOW_SECONDS, Person, approval_socket::exchange, fresh_request_id, machine_token,
};
use super::super::{
    correlation, organization_reads::call_reply, person_link_bearer, read_wire, send_frame,
};
use super::{
    FIRST_MACHINE, LinkRoute, PersonLinkEdgeHost, create, dial, enroll, expect, expect_created,
    manager, read, setup, subscribe,
};
use crate::ConformanceResult as Result;
use central_link_protocol::{
    DataFrame, LinkFrame, LinkRequest, ReplyPayload, RequestPayload, SessionRequestProof,
    session_lifecycle_rpc::RegisterFleetSessionRpc,
};
use fleet_identity_protocol::{OrganizationId, RegisterFleetSessionReply};
use reqwest_websocket::WebSocket;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use workspace_ids::{ActorIdentityId, PostId, SessionRef, WorkspaceId};
use workspace_model::{
    ActorRef, Addressee, Caller, ChangePosition, ItemRef, NotificationSetting, ProjectRole,
    ReadScope, WorkspaceAnswer, WorkspaceOperation as Op, WorkspaceRequest, WorkspaceResult,
};

pub(super) const ALL_TOPICS: [&str; 5] = ["approvals", "machines", "boards", "inbox", "workspaces"];
pub(super) const DISCOVER_TOPICS: [&str; 2] = ["approvals", "workspaces"];
pub(super) const WORKSPACE_ONE: &str = "Live sync boards workspace";

pub(super) async fn web_with(
    host: &impl PersonLinkEdgeHost,
    mut person: Person,
    now: i64,
    permissions: &[&str],
) -> Result<WebSocket> {
    person.permissions = permissions.iter().map(|p| (*p).to_owned()).collect();
    let token = person_link_bearer(&person, now, 3600, 7200)?;
    dial(
        host.public_client(),
        &host.person_url(host.organization()),
        &token,
    )
    .await
}

pub(super) async fn owner_socket(host: &impl PersonLinkEdgeHost, now: i64) -> Result<WebSocket> {
    let mut person = manager(host.organization())?;
    person.second_factor_at = Some(now - 60);
    person
        .permissions
        .extend(["workspace:manageOrgSettings", "workspace:joinAny"].map(str::to_owned));
    let token = person_link_bearer(&person, now, 3600, 7200)?;
    dial(
        host.public_client(),
        &host.person_url(host.organization()),
        &token,
    )
    .await
}

pub(super) async fn expect_topics(socket: &mut WebSocket, topics: &[&str]) -> Result<()> {
    expect(socket, json!({"kind":"centralChanged","topics":topics})).await
}

/// A `subscribeChanges` barrier: any unsolicited `centralChanged` queued ahead of
/// `changesSubscribed` fails immediately.
pub(super) async fn assert_silent(socket: &mut WebSocket, topics: &[&str]) -> Result<()> {
    subscribe(socket, topics, topics).await
}

pub(super) async fn rpc_call<Req: Serialize, Res: DeserializeOwned>(
    socket: &mut WebSocket,
    org: &str,
    call: &str,
    body: &Req,
    serial: u32,
) -> Result<Res> {
    let correlation_id = format!("019f0000-0000-7000-8000-{serial:012x}");
    let reply = exchange(
        socket,
        &correlation_id,
        call,
        org,
        &serde_json::to_value(body)?,
    )
    .await?;
    Ok(serde_json::from_slice(&reply.answer()?)?)
}

pub(super) struct RegisteredMachine {
    socket: WebSocket,
    pub(super) address: SessionRef,
    proof: SessionRequestProof,
    serial: u16,
}

impl RegisteredMachine {
    pub(super) async fn open(
        host: &impl PersonLinkEdgeHost,
        workspace: &str,
        machine_id: &str,
    ) -> Result<Self> {
        let org = host.organization();
        let enrolled = enroll(host, machine_id, &[workspace]).await?;
        let token = machine_token(
            org,
            machine_id,
            &enrolled.enrollment,
            NOW_SECONDS,
            enrolled.grant_expires_at,
        )?;
        let mut socket = dial(
            host.public_client(),
            &LinkRoute::Machine.sibling(&host.person_url(org))?,
            &token,
        )
        .await?;
        let _ = read(&mut socket, "machine welcome").await?;
        use crate::session_link_scenarios::{answer, call, register};
        let organization: OrganizationId = org.to_owned().try_into()?;
        let mut reg = register("live-sync-agent")?;
        reg.workspace_id = Some(workspace.parse()?);
        let reply = call::<RegisterFleetSessionRpc>(&mut socket, &organization, reg).await?;
        let RegisterFleetSessionReply::Registered {
            central_session_id,
            address,
            secret,
        } = answer::<RegisterFleetSessionRpc>(reply, &organization)?
        else {
            return Err("machine failed to register session".into());
        };
        Ok(Self {
            socket,
            address,
            proof: SessionRequestProof {
                central_session_id,
                secret,
            },
            serial: 0x3000,
        })
    }

    pub(super) async fn workspace_op(
        &mut self,
        workspace: Option<&WorkspaceId>,
        operation: Op,
    ) -> Result<WorkspaceResult> {
        let request_id = fresh_request_id(NOW_SECONDS)?.parse()?;
        self.workspace_op_with_id(workspace, request_id, operation)
            .await
    }

    pub(super) async fn workspace_op_with_id(
        &mut self,
        workspace: Option<&WorkspaceId>,
        request_id: workspace_ids::RequestId,
        operation: Op,
    ) -> Result<WorkspaceResult> {
        self.serial += 1;
        let correlation_id = correlation(self.serial)?;
        let request = LinkRequest::new(
            correlation_id.clone(),
            Caller::Session(self.address.clone()),
            RequestPayload::Workspace(WorkspaceRequest {
                request_id: Some(request_id),
                workspace_id: workspace.cloned(),
                operation,
            }),
        )?
        .with_session_proof(self.proof.clone());
        send_frame(
            &mut self.socket,
            LinkFrame::Data(DataFrame::Request {
                request: Box::new(request),
            }),
        )
        .await?;
        let LinkFrame::Data(DataFrame::Reply {
            correlation_id: replied,
            result,
        }) = read_wire(&mut self.socket, "machine workspace reply").await?
        else {
            return Err("expected machine workspace reply".into());
        };
        assert_eq!(replied, correlation_id);
        let ReplyPayload::Workspace(reply) = *result else {
            return Err("expected workspace reply payload".into());
        };
        Ok(reply.result)
    }
}

pub async fn boards_and_inbox(host: &impl PersonLinkEdgeHost) -> Result<()> {
    setup(host).await?;
    let org = host.organization();
    let mut writer = owner_socket(host, NOW_SECONDS).await?;
    let ws_str = fresh_request_id(NOW_SECONDS)?;
    expect_created(
        &create(&mut writer, org, &ws_str, WORKSPACE_ONE, 1).await?,
        &ws_str,
        WORKSPACE_ONE,
    )?;
    let ws_id: WorkspaceId = ws_str.parse()?;
    let mut machine = RegisteredMachine::open(host, &ws_str, FIRST_MACHINE).await?;

    let mut observer = web_with(host, manager(org)?, NOW_SECONDS, &["organization:view"]).await?;
    let mut discover_only =
        web_with(host, manager(org)?, NOW_SECONDS, &["workspace:discover"]).await?;
    let mut restricted = web_with(host, manager(org)?, NOW_SECONDS, &[]).await?;
    subscribe(&mut observer, &ALL_TOPICS, &ALL_TOPICS).await?;
    subscribe(&mut discover_only, &ALL_TOPICS, &DISCOVER_TOPICS).await?;
    subscribe(&mut restricted, &ALL_TOPICS, &["approvals"]).await?;

    // Non-board writes (CreateArea, CreateProject without lead, CreateDeliverable, CreateIssue) -> 0 notices.
    let WorkspaceResult::Done(WorkspaceAnswer::Created {
        item: ItemRef::Area(area_id),
        ..
    }) = machine
        .workspace_op(
            Some(&ws_id),
            Op::CreateArea {
                name: "Platform".to_owned().try_into()?,
                description: "Core area".to_owned().try_into()?,
            },
        )
        .await?
    else {
        return Err("expected Created area".into());
    };
    let WorkspaceResult::Done(WorkspaceAnswer::Created {
        item: ItemRef::Project(project_id),
        ..
    }) = machine
        .workspace_op(
            Some(&ws_id),
            Op::CreateProject {
                area_id: area_id.clone(),
                title: "Live sync".to_owned().try_into()?,
                description: "No lead project".to_owned().try_into()?,
                lead: None,
            },
        )
        .await?
    else {
        return Err("expected Created project".into());
    };
    let WorkspaceResult::Done(WorkspaceAnswer::Created {
        item: ItemRef::Deliverable(deliverable_id),
        ..
    }) = machine
        .workspace_op(
            Some(&ws_id),
            Op::CreateDeliverable {
                project_id: project_id.clone(),
                title: "DEL-LS-2".to_owned().try_into()?,
            },
        )
        .await?
    else {
        return Err("expected Created deliverable".into());
    };
    assert!(matches!(
        machine
            .workspace_op(
                Some(&ws_id),
                Op::CreateIssue {
                    deliverable_id,
                    title: "Silent issue".to_owned().try_into()?,
                },
            )
            .await?,
        WorkspaceResult::Done(WorkspaceAnswer::Created { .. })
    ));
    assert_silent(&mut observer, &ALL_TOPICS).await?;

    // Agent CreateThread (unaddressed) -> ["boards"] only.
    let WorkspaceResult::Done(WorkspaceAnswer::Created {
        item: ItemRef::Thread(thread_id),
        ..
    }) = machine
        .workspace_op(
            Some(&ws_id),
            Op::CreateThread {
                area_id: area_id.clone(),
                title: "Topic one".to_owned().try_into()?,
                body: "Opening post".to_owned().try_into()?,
                addressees: vec![],
            },
        )
        .await?
    else {
        return Err("expected Created thread".into());
    };
    expect_topics(&mut observer, &["boards"]).await?;
    assert_silent(&mut observer, &ALL_TOPICS).await?;

    let posts = call_reply(
        &mut writer,
        20,
        org,
        "listThreadPosts",
        json!({"operationId":fresh_request_id(NOW_SECONDS)?,"workspaceId":ws_str,"threadId":thread_id,"limit":10}),
    )
    .await?;
    let agent_actor: ActorIdentityId = posts
        .pointer("/posts/0/authorActorId")
        .and_then(Value::as_str)
        .ok_or("missing authorActorId")?
        .parse()?;

    // SetNotifications -> 0 notices.
    assert!(matches!(
        machine
            .workspace_op(
                Some(&ws_id),
                Op::SetNotifications {
                    thread_id: thread_id.clone(),
                    setting: NotificationSetting::Off,
                },
            )
            .await?,
        WorkspaceResult::Done(WorkspaceAnswer::Updated { .. })
    ));
    assert_silent(&mut observer, &ALL_TOPICS).await?;

    // Agent ThreadPost unaddressed -> ["boards"]; addressed -> ["boards", "inbox"] in one frame.
    assert!(matches!(
        machine
            .workspace_op(
                Some(&ws_id),
                Op::ThreadPost {
                    thread_id: thread_id.clone(),
                    body: "Unaddressed agent reply".to_owned().try_into()?,
                    addressees: vec![],
                },
            )
            .await?,
        WorkspaceResult::Done(WorkspaceAnswer::Created { .. })
    ));
    expect_topics(&mut observer, &["boards"]).await?;

    let post_op_id: workspace_ids::RequestId = fresh_request_id(NOW_SECONDS)?.parse()?;
    let addressed_post = Op::ThreadPost {
        thread_id: thread_id.clone(),
        body: "Addressed agent reply".to_owned().try_into()?,
        addressees: vec![Addressee::Actor {
            actor_identity_id: agent_actor.clone(),
        }],
    };
    let WorkspaceResult::Done(WorkspaceAnswer::Created { position, .. }) = machine
        .workspace_op_with_id(Some(&ws_id), post_op_id.clone(), addressed_post.clone())
        .await?
    else {
        return Err("expected Created post".into());
    };
    expect_topics(&mut observer, &["boards", "inbox"]).await?;

    // T3: Agent ThreadPost 24h replay (same request_id) and NotFound thread -> 0 notices.
    assert!(matches!(
        machine
            .workspace_op_with_id(Some(&ws_id), post_op_id, addressed_post)
            .await?,
        WorkspaceResult::Done(WorkspaceAnswer::Created { .. })
    ));
    assert_silent(&mut observer, &ALL_TOPICS).await?;
    assert!(matches!(
        machine
            .workspace_op(
                Some(&ws_id),
                Op::ThreadPost {
                    thread_id: "019f0000-0000-7000-8000-00000000dead".parse()?,
                    body: "Missing thread".to_owned().try_into()?,
                    addressees: vec![],
                },
            )
            .await?,
        WorkspaceResult::NotFound { .. }
    ));
    assert_silent(&mut observer, &ALL_TOPICS).await?;

    // Agent MarkRead advancing -> ["inbox"]; same or smaller through (fresh request_ids) -> 0 notices (F1).
    assert!(matches!(
        machine
            .workspace_op(
                Some(&ws_id),
                Op::MarkRead {
                    scope: ReadScope::Inbox,
                    through: ChangePosition::try_from(position.get())?,
                },
            )
            .await?,
        WorkspaceResult::Done(WorkspaceAnswer::Marked { .. })
    ));
    expect_topics(&mut observer, &["inbox"]).await?;
    for stale_through in [position.get(), position.get().saturating_sub(1)] {
        assert!(matches!(
            machine
                .workspace_op(
                    Some(&ws_id),
                    Op::MarkRead {
                        scope: ReadScope::Inbox,
                        through: ChangePosition::try_from(stale_through)?,
                    },
                )
                .await?,
            WorkspaceResult::Done(WorkspaceAnswer::Marked { .. })
        ));
        assert_silent(&mut observer, &ALL_TOPICS).await?;
    }

    // Idempotent GrantProjectRole (creator is already Lead) -> Unchanged, 0 notices.
    assert!(matches!(
        machine
            .workspace_op(
                Some(&ws_id),
                Op::GrantProjectRole {
                    project_id: project_id.clone(),
                    role: ProjectRole::Lead,
                    holder: ActorRef::Actor(agent_actor.clone()),
                },
            )
            .await?,
        WorkspaceResult::Done(WorkspaceAnswer::Unchanged { .. })
    ));
    assert_silent(&mut observer, &ALL_TOPICS).await?;

    // Mutating GrantProjectRole & ReleaseProjectRole -> ["inbox"] each.
    assert!(matches!(
        machine
            .workspace_op(
                Some(&ws_id),
                Op::GrantProjectRole {
                    project_id: project_id.clone(),
                    role: ProjectRole::Advisor,
                    holder: ActorRef::Actor(agent_actor.clone()),
                },
            )
            .await?,
        WorkspaceResult::Done(WorkspaceAnswer::Updated { .. })
    ));
    expect_topics(&mut observer, &["inbox"]).await?;

    assert!(matches!(
        machine
            .workspace_op(
                Some(&ws_id),
                Op::ReleaseProjectRole {
                    project_id,
                    role: ProjectRole::Advisor,
                },
            )
            .await?,
        WorkspaceResult::Done(WorkspaceAnswer::Updated { .. })
    ));
    expect_topics(&mut observer, &["inbox"]).await?;

    assert!(matches!(
        machine
            .workspace_op(
                Some(&ws_id),
                Op::ResolveThread {
                    thread_id: thread_id.clone(),
                    closing_post: None,
                },
            )
            .await?,
        WorkspaceResult::Done(WorkspaceAnswer::Updated { .. })
    ));
    expect_topics(&mut observer, &["boards"]).await?;

    // T4: Person postToThread targeting resolved thread -> ThreadArchived refusal, 0 notices.
    let archived = call_reply(
        &mut writer,
        25,
        org,
        "postToThread",
        json!({"operationId":fresh_request_id(NOW_SECONDS)?,"workspaceId":ws_str,"threadId":thread_id,"body":"Late post","addressees":[]}),
    )
    .await?;
    assert_eq!(
        archived.pointer("/reason/kind"),
        Some(&json!("threadArchived")),
        "{archived}"
    );
    assert_silent(&mut observer, &ALL_TOPICS).await?;

    // Second open thread for person PostToThread & SendPersonDirectNudge.
    let WorkspaceResult::Done(WorkspaceAnswer::Created {
        item: ItemRef::Thread(open_thread),
        ..
    }) = machine
        .workspace_op(
            Some(&ws_id),
            Op::CreateThread {
                area_id,
                title: "Person posts".to_owned().try_into()?,
                body: "Open for person".to_owned().try_into()?,
                addressees: vec![],
            },
        )
        .await?
    else {
        return Err("expected second thread".into());
    };
    expect_topics(&mut observer, &["boards"]).await?;

    let unaddressed = call_reply(
        &mut writer,
        21,
        org,
        "postToThread",
        json!({"operationId":fresh_request_id(NOW_SECONDS)?,"workspaceId":ws_str,"threadId":open_thread,"body":"Person plain","addressees":[]}),
    )
    .await?;
    assert!(unaddressed.get("postId").is_some(), "{unaddressed}");
    expect_topics(&mut observer, &["boards"]).await?;

    let addressed_body = json!({
        "operationId": fresh_request_id(NOW_SECONDS)?,
        "workspaceId": ws_str,
        "threadId": open_thread,
        "body": "Person addressed",
        "addressees": [agent_actor]
    });
    let first: PostId = call_reply(&mut writer, 22, org, "postToThread", addressed_body.clone())
        .await?
        .get("postId")
        .and_then(Value::as_str)
        .ok_or("missing postId")?
        .parse()?;
    expect_topics(&mut observer, &["boards", "inbox"]).await?;

    let replayed = call_reply(&mut writer, 23, org, "postToThread", addressed_body).await?;
    assert_eq!(replayed.get("postId"), Some(&json!(first)));
    assert_silent(&mut observer, &ALL_TOPICS).await?;

    // SendPersonDirectNudge -> Delivered, 0 notices.
    let nudge = call_reply(
        &mut writer,
        24,
        org,
        "sendPersonDirectNudge",
        json!({
            "operationId": fresh_request_id(NOW_SECONDS)?,
            "workspaceId": ws_str,
            "targetMachineId": machine.address.machine_id,
            "targetSessionId": machine.address.session_id,
            "body": "Ping agent"
        }),
    )
    .await?;
    assert_eq!(nudge.get("result"), Some(&json!("delivered")), "{nudge}");
    assert_silent(&mut observer, &ALL_TOPICS).await?;
    assert_silent(&mut discover_only, &DISCOVER_TOPICS).await?;
    assert_silent(&mut restricted, &["approvals"]).await
}
