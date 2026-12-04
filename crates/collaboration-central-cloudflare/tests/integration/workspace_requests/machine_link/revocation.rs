use super::*;
use collaboration_central_conformance::fixture_link_reader::read_fixture_frame;
use fleet_contracts::MachinePrincipal;
use serde_json::json;

#[tokio::test]
async fn person_link_revocation_commits_and_closes_the_idle_machine_link() -> Result<()> {
    let fixture = Fixture::new().await?;
    let result = revocation_journey(&fixture).await;
    fixture.close().await?;
    result
}

async fn revocation_journey(fixture: &Fixture) -> Result<()> {
    let mut link = ConnectedLink::open(fixture).await?;
    let origin = fixture.host.signin_origin();
    let person_url = super::person_admission::person_link_url(fixture.host.public_origin());
    let revocation = signed::RevocationJourney {
        private_client: &fixture.client,
        private_origin: &origin,
        person_client: &fixture.client,
        person_url: &person_url,
        organization: ORGANIZATION,
        now: signed::NOW_SECONDS,
    };
    let owner = revocation.prepare().await?;
    let enrollment = fixture.enrollment.as_str();

    revocation
        .expect(&owner, enrollment, json!({"result":"revoked"}))
        .await?;
    if !matches!(read_fixture_frame(&mut link.socket, "revocation link frame").await?, Some(Ok(Message::Close { code, .. }))
        if central_link_protocol::MachineLinkCloseCode::from_code(code.into())
            == Some(central_link_protocol::MachineLinkCloseCode::Revoked))
    {
        return Err("revocation must close the idle socket with the Revoked code".into());
    }
    revocation
        .expect(&owner, enrollment, json!({"result":"alreadyEnded"}))
        .await?;
    let mut rejected = fixture
        .client
        .get(fixture.link_url(ORGANIZATION))
        .bearer_auth(&fixture.token)
        .upgrade()
        .send()
        .await?
        .into_websocket()
        .await?;
    let frame = read_fixture_frame(&mut rejected, "revocation link frame").await?;
    if !matches!(frame, Some(Ok(Message::Close { code, .. })) if
        central_link_protocol::MachineLinkCloseCode::from_code(code.into()) ==
        Some(central_link_protocol::MachineLinkCloseCode::Revoked))
    {
        return Err(
            format!("a verified ended reconnect must close with Revoked: {frame:?}").into(),
        );
    }

    let readback = fixture.runtime().read(Statement {
        sql: "SELECT m.state AS machine_state,(SELECT json_group_array(workspace_id) FROM (SELECT workspace_id FROM login_machine_allowances WHERE machine_id=m.machine_id AND state='active' ORDER BY allowance_id)),m.enrollment_generation,a.state,a.end_reason,a.permission_checked,(SELECT COUNT(*) FROM signin_change_records WHERE kind='machineRevoked' AND target_id=a.approval_id AND actor_person_id=? AND permission_checked='machine:revoke') AS audit_records FROM login_machine_approvals a JOIN login_machines m USING(machine_id) WHERE a.approval_id=?",
        args: vec![SqlValue::Text(owner.id), SqlValue::Text(enrollment.to_owned())],
    }).await?;
    if readback.rows
        != vec![vec![
            SqlValue::Text("revoked".into()),
            SqlValue::Text("[]".into()),
            SqlValue::Integer(2.try_into()?),
            SqlValue::Text("ended".into()),
            SqlValue::Text("owner".into()),
            SqlValue::Text("machine:enroll".into()),
            SqlValue::Integer(1.try_into()?),
        ]]
    {
        return Err("revocation must commit once with the verified actor and permission".into());
    }
    Ok(())
}

#[test]
fn issuer_one_machine_id_vectors_are_closed_on_this_host() -> Result<()> {
    use fleet_contracts::{DecideDeviceLogin, MachineTokenDecision, PresentedMachine};

    fn round_trip<Wire: serde::de::DeserializeOwned + serde::Serialize>(
        value: serde_json::Value,
    ) -> Option<serde_json::Value> {
        serde_json::from_value::<Wire>(value)
            .ok()
            .and_then(|decoded| serde_json::to_value(decoded).ok())
    }

    signed::check_machine_identity_vectors(
        round_trip::<DecideDeviceLogin>,
        round_trip::<PresentedMachine>,
        round_trip::<MachineTokenDecision>,
        round_trip::<MachinePrincipal>,
    )
}

#[tokio::test]
async fn person_link_revocation_closes_the_worker_link_with_an_unread_reply() -> Result<()> {
    let fixture = Fixture::new().await?;
    let result = revoke_with_unread_reply(&fixture).await;
    fixture.close().await?;
    result
}

async fn revoke_with_unread_reply(fixture: &Fixture) -> Result<()> {
    use central_link_protocol::{LinkRequest, RequestPayload};
    use workspace_model::{WorkspaceOperation, WorkspaceRequest};

    let mut link = ConnectedLink::open_with_session(fixture).await?;
    let origin = fixture.host.signin_origin();
    let person_url = super::person_admission::person_link_url(fixture.host.public_origin());
    let revocation = signed::RevocationJourney {
        private_client: &fixture.client,
        private_origin: &origin,
        person_client: &fixture.client,
        person_url: &person_url,
        organization: ORGANIZATION,
        now: signed::NOW_SECONDS,
    };
    let owner = revocation.prepare().await?;
    let request_id: workspace_model::RequestId = "019f0000-0000-7000-8000-00000000e311".parse()?;
    let request = LinkRequest::new(
        "019f0000-0000-7000-8000-00000000e310".parse()?,
        super::fixture::session_caller()?,
        RequestPayload::Workspace(WorkspaceRequest {
            request_id: Some(request_id.clone()),
            workspace_id: None,
            operation: WorkspaceOperation::CreateWorkspace {
                name: "Unread reply".to_owned().try_into()?,
            },
        }),
    )?
    .with_session_proof(
        link.proof()
            .ok_or("unread reply fixture has no session proof")?,
    );
    super::fixture::send(
        &mut link.socket,
        &DataFrame::Request {
            request: Box::new(request),
        },
    )
    .await?;
    let mut applied = false;
    for _ in 0..24 {
        let read = fixture
            .runtime()
            .read(Statement {
                sql: "SELECT request_id FROM runtime_request_log WHERE request_id=?",
                args: vec![SqlValue::Text(request_id.to_string())],
            })
            .await?;
        if !read.rows.is_empty() {
            applied = true;
            break;
        }
    }
    if !applied {
        return Err("request never committed while leaving its reply unread".into());
    }
    revocation
        .expect(
            &owner,
            fixture.enrollment.as_str(),
            json!({"result":"revoked"}),
        )
        .await?;
    let Some(Ok(Message::Text(_))) =
        read_fixture_frame(&mut link.socket, "revocation link frame").await?
    else {
        return Err("the socket did not retain its pre-revocation reply".into());
    };
    if !matches!(read_fixture_frame(&mut link.socket, "revocation link frame").await?, Some(Ok(Message::Close { code, .. }))
        if central_link_protocol::MachineLinkCloseCode::from_code(code.into())
            == Some(central_link_protocol::MachineLinkCloseCode::Revoked))
    {
        return Err("workerd did not send the Revoked close behind the unread reply".into());
    }
    Ok(())
}

#[tokio::test]
async fn valid_uuid_for_the_wrong_stored_client_is_corrupt() -> Result<()> {
    let fixture = Fixture::new().await?;
    let result = mismatched_stored_client(&fixture).await;
    fixture.close().await?;
    result
}

async fn mismatched_stored_client(fixture: &Fixture) -> Result<()> {
    use central_storage::{
        AlarmUpdate, BatchOutcome, GuardedStatement, RowExpectation, StatementBatch,
    };
    use reqwest_websocket::RequestBuilderExt;

    let runtime = fixture.runtime();
    let result = runtime.run_batch(StatementBatch {
        statements: vec![GuardedStatement {
            statement: Statement {
                sql: "UPDATE login_machine_approvals SET machine_client_id=? WHERE approval_id=?",
                args: vec![
                    SqlValue::Text("019f0000-0000-7000-8000-00000000e600".to_owned()),
                    SqlValue::Text(fixture.enrollment.as_str().to_owned()),
                ],
            },
            expect: RowExpectation::Exactly(1),
        }],
        alarm: AlarmUpdate::Unchanged,
    }).await?;
    if !matches!(result, BatchOutcome::Applied { .. }) {
        return Err("fixture must change exactly one stored client ID".into());
    }
    let client = &fixture.client;
    let response = client
        .get(fixture.link_url(ORGANIZATION))
        .bearer_auth(&fixture.token)
        .upgrade()
        .send()
        .await?;
    if response.status() != reqwest::StatusCode::SERVICE_UNAVAILABLE {
        return Err(format!(
            "expected corrupt storage to return 503, got {}",
            response.status()
        )
        .into());
    }
    Ok(())
}
