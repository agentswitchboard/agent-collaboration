//! Lazy expiry on the governance lists (`data-and-access-spec` DA-R3,
//! `LUNA-651`) over real Person WebSockets and the organization store. A list
//! that finds nothing due answers while the organization turn is held. Two
//! lists that find the same row due both answer with it expired, and the row
//! records exactly one expiry: the second list waits for the turn the first
//! holds while it commits, then rereads and finds nothing left to expire.
use super::fixture::{receive, send, signed_clock};
use super::typed_calls::connect;
use central_link_protocol::{
    CentralCall, CentralCallReply, CorrelationId, DataFrame, LinkFrame, TypedCallResult,
    person_link_rpc::{
        PersonSessionApprovalOp, PersonSessionApprovalReply, WorkspaceJoinRequestOp,
        WorkspaceJoinRequestReply,
    },
    session_action_approval_rpc::{SessionActionApprovalOp, SessionActionApprovalReply},
};
use central_storage::{
    AlarmUpdate, BatchOutcome, GuardedStatement, RowExpectation, SafeInteger, SqlValue, Statement,
    StatementBatch,
};
use collaboration_central_conformance::{
    ConformanceResult as Result,
    session_link_scenarios::{SESSION_WORKSPACE, workspace_member_batch},
    signin_fixtures::{
        self as signed,
        person_link::{LinkRoute, client_link_bearer},
    },
};
use collaboration_central_tokio::test_support::{
    MachineLinkFixture as Fixture, start_session_link_fixture,
};
use fleet_identity_protocol::{HarnessKind, OrganizationId};
use fleet_rpc::Envelope;
use reqwest_websocket::{RequestBuilderExt, WebSocket};
use serde_json::json;
use workspace_model::workspace_membership::{JoinRequestState, WorkspaceRole};

/// One answer to a typed call on a Person socket.
type Answer = TypedCallResult<CentralCallReply>;

fn organization() -> Result<OrganizationId> {
    Ok(signed::ORGANIZATION.to_owned().try_into()?)
}

fn text(value: &str) -> SqlValue {
    SqlValue::Text(value.to_owned())
}

/// The organization floor and the owner's and member's active person floors,
/// at the revisions their signed fixture identities carry.
async fn floors(fixture: &Fixture) -> Result<()> {
    let runtime = fixture.host.central(&fixture.organization_id).await?;
    for floor in [
        json!({"kind":"organization", "organizationId":signed::ORGANIZATION, "revision":3,
            "state":"active", "permissionPolicyDigest":signed::POLICY}),
        json!({"kind":"person", "organizationId":signed::ORGANIZATION, "personId":signed::OWNER,
            "subjectId":signed::OWNER_SUBJECT, "revision":4, "state":"active"}),
        json!({"kind":"person", "organizationId":signed::ORGANIZATION, "personId":signed::MEMBER,
            "subjectId":signed::MEMBER_SUBJECT, "revision":1, "state":"active"}),
    ] {
        runtime
            .deliver_authorization_revision(&serde_json::from_value(floor)?)
            .await?;
    }
    Ok(())
}

/// Floors, and the machine owner as the session workspace's manager.
async fn seed(fixture: &Fixture) -> Result<()> {
    floors(fixture).await?;
    let runtime = fixture.host.central(&fixture.organization_id).await?;
    let added = runtime
        .runtime()
        .statement_host()
        .run_batch(workspace_member_batch(SESSION_WORKSPACE, signed::OWNER))
        .await?;
    if !matches!(added, BatchOutcome::Applied { .. }) {
        return Err("the owner's workspace membership was not stored".into());
    }
    Ok(())
}

/// A Person link on `/ws/cli` for `person`, who may also discover workspaces.
async fn person_socket(fixture: &Fixture, mut person: signed::Person) -> Result<WebSocket> {
    person.permissions.push("workspace:discover".to_owned());
    let bearer = client_link_bearer(&person, LinkRoute::Cli, signed::NOW_SECONDS, 300, 600)?;
    let link = fixture.url(fixture.organization_id.as_str());
    let url = format!("{}/ws/cli", link.strip_suffix("/link").ok_or("link url")?);
    Ok(fixture
        .client()?
        .get(url)
        .upgrade()
        .protocols(["switchboard.v1".to_owned(), format!("bearer.{bearer}")])
        .send()
        .await?
        .into_websocket()
        .await?)
}

async fn owner_socket(fixture: &Fixture) -> Result<WebSocket> {
    person_socket(
        fixture,
        signed::Person::owner(signed::ORGANIZATION, signed::NOW_SECONDS)?,
    )
    .await
}

/// Send one typed call; its answer is read separately with [`answer_to`].
async fn send_call(
    socket: &mut WebSocket,
    serial: u16,
    request: CentralCall,
) -> Result<CorrelationId> {
    let correlation: CorrelationId =
        format!("019f0000-0000-7000-8000-0000000f{serial:04x}").parse()?;
    send(
        socket,
        &LinkFrame::Data(DataFrame::CallCentral {
            correlation_id: correlation.clone(),
            request: Box::new(request),
        }),
    )
    .await?;
    Ok(correlation)
}

async fn answer_to(socket: &mut WebSocket, correlation: &CorrelationId) -> Result<Answer> {
    match receive(socket).await? {
        LinkFrame::Data(DataFrame::CentralCallReply {
            correlation_id,
            result,
        }) if &correlation_id == correlation => Ok(*result),
        other => Err(format!("expected the correlated reply, got {other:?}").into()),
    }
}

async fn call(socket: &mut WebSocket, serial: u16, request: CentralCall) -> Result<Answer> {
    let correlation = send_call(socket, serial, request).await?;
    answer_to(socket, &correlation).await
}

fn join_call(body: WorkspaceJoinRequestOp) -> Result<CentralCall> {
    Ok(CentralCall::WorkspaceJoinRequest(Envelope {
        target: organization()?,
        body,
    }))
}

fn list_my_join_requests() -> Result<CentralCall> {
    join_call(WorkspaceJoinRequestOp::ListMyJoinRequests {
        after: None,
        limit: 10u16.try_into()?,
    })
}

fn list_workspace_join_requests() -> Result<CentralCall> {
    join_call(WorkspaceJoinRequestOp::ListWorkspaceJoinRequests {
        workspace_id: SESSION_WORKSPACE.parse()?,
        after: None,
        limit: 10u16.try_into()?,
    })
}

fn list_my_session_approvals() -> Result<CentralCall> {
    Ok(CentralCall::PersonSessionApproval(Envelope {
        target: organization()?,
        body: PersonSessionApprovalOp::ListMyMachineSessionApprovals {
            workspace_id: Some(SESSION_WORKSPACE.parse()?),
            kind: None,
            after: None,
            limit: serde_json::from_value(json!(10))?,
        },
    }))
}

/// The member asks to join the session workspace over their Person link; the
/// pending request's id.
async fn request_join(member: &mut WebSocket) -> Result<String> {
    let requested = call(
        member,
        0x01,
        join_call(WorkspaceJoinRequestOp::RequestJoin {
            operation_id: "019f0000-0000-7000-8000-0000000fa001".parse()?,
            workspace_id: SESSION_WORKSPACE.parse()?,
            requested_role: WorkspaceRole::WorkspaceOperator,
            note: None,
        })?,
    )
    .await?;
    match requested {
        TypedCallResult::Answered {
            reply: CentralCallReply::WorkspaceJoinRequest(Envelope { body, .. }),
        } => match *body {
            WorkspaceJoinRequestReply::Requested { request } => {
                Ok(request.join_request_id.to_string())
            }
            other => Err(format!("the join request was not stored: {other:?}").into()),
        },
        other => Err(format!("the join request was refused: {other:?}").into()),
    }
}

/// The enrolled Mac raises a session admission over its machine link; the
/// pending approval's id.
async fn raise_admission(fixture: &Fixture) -> Result<String> {
    let mut machine = connect(fixture).await?;
    let raised = call(
        &mut machine,
        0x02,
        CentralCall::SessionActionApproval(Envelope {
            target: organization()?,
            body: SessionActionApprovalOp::RequestSessionAdmission {
                operation_id: "019f0000-0000-7000-8000-0000000fa002".parse()?,
                workspace_id: SESSION_WORKSPACE.parse()?,
                agent_session_id: "expiry-race-chat".parse()?,
                harness: HarnessKind::Codex,
            },
        }),
    )
    .await?;
    match raised {
        TypedCallResult::Answered {
            reply:
                CentralCallReply::SessionActionApproval(Envelope {
                    body: SessionActionApprovalReply::Pending { approval },
                    ..
                }),
        } => Ok(approval.approval_id.to_string()),
        other => Err(format!("the session admission was not raised: {other:?}").into()),
    }
}

/// Make the pending approval row `approval_id` due at Central's current time,
/// without moving the clock.
async fn make_due(fixture: &Fixture, approval_id: &str) -> Result<()> {
    let runtime = fixture.host.central(&fixture.organization_id).await?;
    let changed = runtime
        .runtime()
        .statement_host()
        .run_batch(StatementBatch {
            statements: vec![GuardedStatement {
                statement: Statement {
                    sql: "UPDATE durable_action_approvals SET expires_at=created_at WHERE approval_id=? AND state='pending'",
                    args: vec![text(approval_id)],
                },
                expect: RowExpectation::Exactly(1),
            }],
            alarm: AlarmUpdate::Unchanged,
        })
        .await?;
    if !matches!(changed, BatchOutcome::Applied { .. }) {
        return Err(format!("{approval_id} could not be made due").into());
    }
    Ok(())
}

/// How many expiry audit events the system clock recorded for one approval.
async fn expiry_events(fixture: &Fixture, approval_id: &str) -> Result<i64> {
    let runtime = fixture.host.central(&fixture.organization_id).await?;
    let counted = runtime
        .runtime()
        .statement_host()
        .read(Statement {
            sql: "SELECT COUNT(*) FROM workspace_governance_events WHERE join_request_id=? AND actor_kind='system_clock'",
            args: vec![text(approval_id)],
        })
        .await?;
    match counted.rows.as_slice() {
        [row] => match row.as_slice() {
            [SqlValue::Integer(count)] => Ok(SafeInteger::get(*count)),
            other => Err(format!("unexpected count row: {other:?}").into()),
        },
        other => Err(format!("unexpected count rows: {other:?}").into()),
    }
}

/// Answers `request` on `socket` while the test holds the organization turn,
/// failing if the list waits for that turn instead.
async fn answers_under_the_held_turn(
    fixture: &Fixture,
    socket: &mut WebSocket,
    serial: u16,
    request: CentralCall,
    what: &str,
) -> Result<Answer> {
    let runtime = fixture.host.central(&fixture.organization_id).await?;
    let execution = runtime.runtime();
    let correlation = send_call(socket, serial, request).await?;
    tokio::select! {
        biased;
        answer = answer_to(socket, &correlation) => answer,
        () = execution.until_central_waiting(1) => {
            Err(format!("{what} waited for the held organization turn").into())
        }
        () = execution.until_admission_waiting(1) => {
            Err(format!("{what} waited for the held organization turn as an admission").into())
        }
    }
}

/// Two lists on two sockets find the same row due. The first is held at its
/// expiry commit; the second is sent then, and must wait for the organization
/// turn rather than plan the same ending. Both answers, first then second.
async fn race_two_due_lists(
    fixture: &Fixture,
    first: &mut WebSocket,
    second: &mut WebSocket,
    list: impl Fn() -> Result<CentralCall>,
) -> Result<[Answer; 2]> {
    let runtime = fixture.host.central(&fixture.organization_id).await?;
    let execution = runtime.runtime();
    let mut hold = runtime.hold_governance_expiry_commit();

    let first_call = send_call(first, 0x20, list()?).await?;
    tokio::select! {
        biased;
        () = hold.until_held() => {}
        answer = answer_to(first, &first_call) => {
            return Err(format!("the first list answered before any expiry commit: {answer:?}").into());
        }
    }

    // The first list's expiry is planned and waits at its commit.
    let second_call = send_call(second, 0x21, list()?).await?;
    let early_second = tokio::select! {
        biased;
        answer = answer_to(second, &second_call) => Some(answer?),
        () = execution.until_central_waiting(1) => None,
    };
    hold.release();
    let first_answer = answer_to(first, &first_call).await?;
    let second_answer = match early_second {
        Some(answer) => answer,
        None => answer_to(second, &second_call).await?,
    };
    Ok([first_answer, second_answer])
}

/// The join requests a Workspace Manager's page lists, with their states.
fn workspace_page(answer: &Answer) -> Option<Vec<(String, JoinRequestState)>> {
    match answer {
        TypedCallResult::Answered {
            reply: CentralCallReply::WorkspaceJoinRequest(Envelope { body, .. }),
        } => match body.as_ref() {
            WorkspaceJoinRequestReply::WorkspaceRequestsPage {
                requests,
                next: None,
            } => Some(
                requests
                    .iter()
                    .map(|request| (request.join_request_id.to_string(), request.state))
                    .collect(),
            ),
            _ => None,
        },
        _ => None,
    }
}

/// The requests a requester's own page lists, with their states.
fn my_page(answer: &Answer) -> Option<Vec<(String, JoinRequestState)>> {
    match answer {
        TypedCallResult::Answered {
            reply: CentralCallReply::WorkspaceJoinRequest(Envelope { body, .. }),
        } => match body.as_ref() {
            WorkspaceJoinRequestReply::MyRequestsPage {
                requests,
                next: None,
            } => Some(
                requests
                    .iter()
                    .map(|request| (request.join_request_id.to_string(), request.state))
                    .collect(),
            ),
            _ => None,
        },
        _ => None,
    }
}

/// The session approvals a Mac owner's page lists, with their states.
fn approvals_page(answer: &Answer) -> Option<Vec<(String, JoinRequestState)>> {
    match answer {
        TypedCallResult::Answered {
            reply: CentralCallReply::PersonSessionApproval(Envelope { body, .. }),
        } => match body.as_ref() {
            PersonSessionApprovalReply::Page {
                approvals,
                next: None,
            } => Some(
                approvals
                    .iter()
                    .map(|approval| (approval.approval_id.to_string(), approval.state))
                    .collect(),
            ),
            _ => None,
        },
        _ => None,
    }
}

/// Each answer is a page listing only `id`, in `state`.
fn expect_pages(
    answers: &[Answer],
    page: impl Fn(&Answer) -> Option<Vec<(String, JoinRequestState)>>,
    id: &str,
    state: JoinRequestState,
    what: &str,
) -> Result<()> {
    for (position, answer) in answers.iter().enumerate() {
        if page(answer) != Some(vec![(id.to_owned(), state)]) {
            return Err(format!(
                "{what} list {position} did not page {id} as {state:?}: {answer:?}"
            )
            .into());
        }
    }
    Ok(())
}

#[tokio::test]
async fn governance_lists_with_nothing_due_answer_while_the_turn_is_held() -> Result<()> {
    let fixture = start_session_link_fixture(signed_clock()?).await?;
    let observed = async {
        seed(&fixture).await?;
        let mut member = person_socket(
            &fixture,
            signed::Person::member(signed::ORGANIZATION, signed::NOW_SECONDS)?,
        )
        .await?;
        let join_request = request_join(&mut member).await?;
        let approval = raise_admission(&fixture).await?;
        let mut owner = owner_socket(&fixture).await?;
        // The owner's link is admitted before the turn is held.
        let admitted = call(&mut owner, 0x03, list_my_join_requests()?).await?;
        if my_page(&admitted) != Some(Vec::new()) {
            return Err(format!("the owner has no join requests: {admitted:?}").into());
        }

        let runtime = fixture.host.central(&fixture.organization_id).await?;
        let held = runtime.runtime().take_central_turn().await;
        let mine = answers_under_the_held_turn(
            &fixture,
            &mut member,
            0x10,
            list_my_join_requests()?,
            "ListMyJoinRequests",
        )
        .await?;
        let managed = answers_under_the_held_turn(
            &fixture,
            &mut owner,
            0x11,
            list_workspace_join_requests()?,
            "ListWorkspaceJoinRequests",
        )
        .await?;
        let approvals = answers_under_the_held_turn(
            &fixture,
            &mut owner,
            0x12,
            list_my_session_approvals()?,
            "ListMyMachineSessionApprovals",
        )
        .await?;
        drop(held);

        let pending = JoinRequestState::Pending;
        expect_pages(
            &[mine],
            my_page,
            &join_request,
            pending,
            "ListMyJoinRequests",
        )?;
        expect_pages(
            &[managed],
            workspace_page,
            &join_request,
            pending,
            "ListWorkspaceJoinRequests",
        )?;
        expect_pages(
            &[approvals],
            approvals_page,
            &approval,
            pending,
            "ListMyMachineSessionApprovals",
        )?;
        Ok(())
    }
    .await;
    fixture.close().await?;
    observed
}

#[tokio::test]
async fn two_lists_that_find_one_join_request_due_both_answer_and_expire_it_once() -> Result<()> {
    let fixture = start_session_link_fixture(signed_clock()?).await?;
    let observed = async {
        seed(&fixture).await?;
        let mut member = person_socket(
            &fixture,
            signed::Person::member(signed::ORGANIZATION, signed::NOW_SECONDS)?,
        )
        .await?;
        let join_request = request_join(&mut member).await?;
        let mut first = owner_socket(&fixture).await?;
        let mut second = owner_socket(&fixture).await?;
        // Both links are admitted, and the request is pending and not yet due.
        for (serial, socket) in [(0x04, &mut first), (0x05, &mut second)] {
            let before = call(socket, serial, list_workspace_join_requests()?).await?;
            expect_pages(
                &[before],
                workspace_page,
                &join_request,
                JoinRequestState::Pending,
                "an admitting",
            )?;
        }

        make_due(&fixture, &join_request).await?;
        let answers = race_two_due_lists(
            &fixture,
            &mut first,
            &mut second,
            list_workspace_join_requests,
        )
        .await?;
        expect_pages(
            &answers,
            workspace_page,
            &join_request,
            JoinRequestState::Expired,
            "a racing",
        )?;
        let events = expiry_events(&fixture, &join_request).await?;
        if events != 1 {
            return Err(
                format!("expected one expiry event for {join_request}, found {events}").into(),
            );
        }
        Ok(())
    }
    .await;
    fixture.close().await?;
    observed
}

#[tokio::test]
async fn two_lists_that_find_one_session_approval_due_both_answer_and_expire_it_once() -> Result<()>
{
    let fixture = start_session_link_fixture(signed_clock()?).await?;
    let observed = async {
        seed(&fixture).await?;
        let approval = raise_admission(&fixture).await?;
        let mut first = owner_socket(&fixture).await?;
        let mut second = owner_socket(&fixture).await?;
        // Both links are admitted, and the approval is pending and not yet due.
        for (serial, socket) in [(0x06, &mut first), (0x07, &mut second)] {
            let before = call(socket, serial, list_my_session_approvals()?).await?;
            expect_pages(
                &[before],
                approvals_page,
                &approval,
                JoinRequestState::Pending,
                "an admitting",
            )?;
        }

        make_due(&fixture, &approval).await?;
        let answers =
            race_two_due_lists(&fixture, &mut first, &mut second, list_my_session_approvals)
                .await?;
        expect_pages(
            &answers,
            approvals_page,
            &approval,
            JoinRequestState::Expired,
            "a racing",
        )?;
        let events = expiry_events(&fixture, &approval).await?;
        if events != 1 {
            return Err(format!("expected one expiry event for {approval}, found {events}").into());
        }
        Ok(())
    }
    .await;
    fixture.close().await?;
    observed
}

#[path = "session_approval_read_races.rs"]
mod session_approval_read_races;
