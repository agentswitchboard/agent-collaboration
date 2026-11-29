//! A person's chosen operation id cannot take an audit key that another
//! enrollment's own transition needs.

use super::fixture::{Fixture, OTHER_MACHINE, start_fixture};
use super::private_enrollment_invalidation::request_token;
use central_link_protocol::person_link_rpc::RevokeOrganizationMachineEnrollmentResult as Answer;
use central_storage::{
    AlarmUpdate, BatchOutcome, GuardedStatement, RowExpectation, SqlValue, Statement,
    StatementBatch,
};
use collaboration_central_conformance::{
    ConformanceResult as Result,
    signin_fixtures::{
        self as signed,
        person_link::{
            PersonLinkFixture, REVOKED_MACHINE_WORKSPACE, revocation_allowance_seed,
            revoke_with_chosen_operation_id,
        },
    },
};
use collaboration_central_tokio::test_support::MACHINE_LINK_FIXTURE_MACHINE;
use fleet_contracts::{DeviceLoginDecision, MachineTokenDecision, MachineTokenRefusal};
use fleet_identity_protocol::EnrollmentId;

#[tokio::test]
async fn a_revoke_operation_id_naming_another_enrollment_leaves_its_idle_expiry_able_to_commit()
-> Result<()> {
    let fixture = start_fixture().await?;
    let result = scoped_audit(&fixture).await;
    fixture.close().await?;
    result
}

async fn scoped_audit(fixture: &Fixture) -> Result<()> {
    // Arrange: two machines, each allowed into the same workspace.
    let runtime = fixture.host.central(&fixture.organization_id).await?;
    let store = runtime.runtime().statement_host();
    if !matches!(
        store
            .run_batch(revocation_allowance_seed(MACHINE_LINK_FIXTURE_MACHINE))
            .await?,
        BatchOutcome::Applied { .. }
    ) {
        return Err("the allowance seed was not applied".into());
    }
    let other_enrollment = approve_other_machine(fixture).await?;
    let other = other_enrollment.as_str();

    // Act: the person revokes the fixture enrollment with the other
    // enrollment's id as its operation id; then the other enrollment idles out.
    let private = reqwest::Client::builder()
        .no_proxy()
        .unix_socket(fixture.signin_socket.clone())
        .build()?;
    let client = fixture.client()?;
    let machine_url = fixture.url(fixture.organization_id.as_str());
    let person_url = format!(
        "{}/person-link",
        machine_url
            .strip_suffix("/link")
            .ok_or("machine route fixture")?
    );
    let revoked = revoke_with_chosen_operation_id(
        PersonLinkFixture {
            client: &client,
            person_url: &person_url,
            machine_url: &machine_url,
            organization: fixture.organization_id.as_str(),
            machine_token: &fixture.token,
        },
        fixture.enrollment_id.as_str(),
        other,
        async |path: &str, body: &serde_json::Value, headers: Vec<(&str, String)>| {
            let mut request = private
                .post(format!("http://central.local{path}"))
                .json(body);
            for (name, value) in headers {
                request = request.header(name, value);
            }
            let response = request.send().await?;
            Ok((response.status().as_u16(), response.bytes().await?.to_vec()))
        },
    )
    .await?;
    set_last_grant_at_idle_boundary(fixture, &other_enrollment).await?;
    let expiry = request_token(fixture, &other_enrollment).await?;

    // Assert: both transitions committed their complete audit sets.
    if revoked != (Answer::Revoked {}) {
        return Err(format!("the chosen-id revoke must revoke: {revoked:?}").into());
    }
    if expiry
        != (MachineTokenDecision::Refuse {
            reason: MachineTokenRefusal::IdleExpired {},
        })
    {
        return Err(format!("the other enrollment must expire idle: {expiry:?}").into());
    }
    let ending = store
        .read(Statement {
            sql: "SELECT state,end_reason FROM login_machine_approvals WHERE approval_id=?",
            args: vec![SqlValue::Text(other.to_owned())],
        })
        .await?
        .rows;
    if ending
        != [vec![
            SqlValue::Text("ended".into()),
            SqlValue::Text("idle".into()),
        ]]
    {
        return Err(
            format!("the other enrollment's idle expiry did not commit: {ending:?}").into(),
        );
    }
    let audit = store
        .read(Statement {
            sql: "SELECT request_id,kind,allowance_state FROM signin_change_records WHERE instr(request_id,?1||':')=1 OR instr(request_id,'personLink:'||?1||':')=1 ORDER BY request_id",
            // Records keyed by the other enrollment's id, as an originating key or a chosen operation id.
            args: vec![SqlValue::Text(other.to_owned())],
        })
        .await?
        .rows;
    let record = |request: String, kind: &str, allowance: Option<&str>| {
        vec![
            SqlValue::Text(request),
            SqlValue::Text(kind.to_owned()),
            allowance.map_or(SqlValue::Null, |state| SqlValue::Text(state.to_owned())),
        ]
    };
    let mut expected = vec![
        record(
            format!("{other}:machineAllowanceChanged:{REVOKED_MACHINE_WORKSPACE}"),
            "machineAllowanceChanged",
            Some("withdrawn"),
        ),
        record(
            format!("{other}:machineExpired:{other}"),
            "machineExpired",
            None,
        ),
        record(
            format!("personLink:{other}:machineAllowanceChanged:{REVOKED_MACHINE_WORKSPACE}"),
            "machineAllowanceChanged",
            Some("withdrawn"),
        ),
        record(
            format!(
                "personLink:{other}:machineRevoked:{}",
                fixture.enrollment_id.as_str()
            ),
            "machineRevoked",
            None,
        ),
    ];
    expected.sort_by_key(|row| match row.first() {
        Some(SqlValue::Text(request)) => request.clone(),
        _ => String::new(),
    });
    if audit != expected {
        return Err(format!("both audit sets must commit whole: {audit:?}").into());
    }
    Ok(())
}

async fn approve_other_machine(fixture: &Fixture) -> Result<EnrollmentId> {
    let runtime = fixture.host.central(&fixture.organization_id).await?;
    let approval = serde_json::from_value(serde_json::json!({
        "organizationId": signed::ORGANIZATION,
        "approver": signed::OWNER,
        "permissionChecked": "machine:enroll",
        "requestId": "019f0000-0000-7000-8000-00000000cd21",
        "machineId": OTHER_MACHINE,
        "label": "Other machine",
        "allowedWorkspaces": [REVOKED_MACHINE_WORKSPACE],
        "approverSecondFactorAt": signed::NOW_SECONDS - 60,
        "codeExpiresAt": signed::NOW_SECONDS + 600,
    }))?;
    match runtime.decide_device_login(&approval).await? {
        DeviceLoginDecision::Approved { enrollment_id, .. } => {
            // Its first grant makes it an active enrollment that can later idle out.
            let grant = request_token(fixture, &enrollment_id).await?;
            if !matches!(grant, MachineTokenDecision::Grant { .. }) {
                return Err(format!("the other machine was not granted: {grant:?}").into());
            }
            Ok(enrollment_id)
        }
        refusal @ DeviceLoginDecision::Refused { .. } => {
            Err(format!("the other machine was not approved: {refusal:?}").into())
        }
    }
}

async fn set_last_grant_at_idle_boundary(
    fixture: &Fixture,
    enrollment: &EnrollmentId,
) -> Result<()> {
    let runtime = fixture.host.central(&fixture.organization_id).await?;
    let _turn = runtime.runtime().take_central_turn().await;
    let idle_at = chrono::DateTime::from_timestamp(
        signed::NOW_SECONDS - signed::MACHINE_IDLE_LIMIT_SECONDS,
        0,
    )
    .ok_or("invalid idle fixture clock")?
    .to_rfc3339();
    let outcome = runtime
        .runtime()
        .statement_host()
        .run_batch(StatementBatch {
            statements: vec![GuardedStatement {
                statement: Statement {
                    sql: "UPDATE login_machine_approvals SET last_grant_at=? WHERE approval_id=?",
                    args: vec![
                        SqlValue::Text(idle_at),
                        SqlValue::Text(enrollment.as_str().to_owned()),
                    ],
                },
                expect: RowExpectation::Exactly(1),
            }],
            alarm: AlarmUpdate::Unchanged,
        })
        .await?;
    if !matches!(outcome, BatchOutcome::Applied { .. }) {
        return Err("could not set the other enrollment's idle deadline".into());
    }
    Ok(())
}
