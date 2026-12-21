//! A person ends a machine's enrollment on the real person socket, and the
//! machine's own link observes it.

use super::{
    NOW_SECONDS, Person, PersonLinkFixture, correlation, dial, expect_pong, fresh_request_id,
    install_floors, open_person, person_link_bearer, read, read_wire, send_frame,
};
use crate::ConformanceResult as Result;
use central_link_protocol::{
    CentralCallReply, CentralLinkRpc, DataFrame, LinkCallRefusal, LinkFrame, MachineLinkCloseCode,
    TypedCallResult,
    person_link_rpc::{
        RevokeOrganizationMachineEnrollment, RevokeOrganizationMachineEnrollmentRefusal as Refusal,
        RevokeOrganizationMachineEnrollmentResult as Answer,
        RevokeOrganizationMachineEnrollmentRpc,
    },
};
use fleet_rpc::Envelope;
use reqwest_websocket::{Message, WebSocket};
use serde_json::Value;
use std::num::NonZeroU32;

const UNKNOWN_ENROLLMENT: &str = "019a61bb-0000-7000-8000-000000000099";

#[derive(Clone, Copy)]
pub enum RevokeCallCase {
    /// Revoked, the idle machine link closes with Revoked, a repeat answers
    /// AlreadyEnded and the machine cannot reconnect.
    Revokes,
    /// A factor exactly at the one-hour limit still permits the revocation.
    RevokesAtFactorLimit,
    /// Only `machine:enroll`, the permission that granted the enrollment.
    NoPermission,
    MissingFactor,
    PastFactorLimit,
    UnknownEnrollment,
    OtherOrganization,
}

/// Returns the operation id of the call that revoked, for the audit readback.
pub async fn check_machine_revoke(
    fixture: PersonLinkFixture<'_>,
    enrollment: &str,
    case: RevokeCallCase,
    post: impl AsyncFn(&str, &Value, Vec<(&'static str, String)>) -> Result<(u16, Vec<u8>)>,
) -> Result<String> {
    let organization = fixture.organization;
    install_floors(organization, &post).await?;
    let mut person = Person::owner(organization, NOW_SECONDS)?;
    person.permissions.push("machine:revoke".to_owned());
    match case {
        RevokeCallCase::NoPermission => person.permissions = vec!["machine:enroll".to_owned()],
        RevokeCallCase::MissingFactor => person.second_factor_at = None,
        RevokeCallCase::RevokesAtFactorLimit => person.second_factor_at = Some(NOW_SECONDS - 3_600),
        RevokeCallCase::PastFactorLimit => person.second_factor_at = Some(NOW_SECONDS - 3_601),
        RevokeCallCase::Revokes
        | RevokeCallCase::UnknownEnrollment
        | RevokeCallCase::OtherOrganization => {}
    }
    let mut machine = dial(fixture.client, fixture.machine_url, fixture.machine_token).await?;
    if !matches!(
        read_wire(&mut machine, "machine Welcome").await?,
        LinkFrame::Data(DataFrame::Welcome { .. })
    ) {
        return Err("the enrolled machine was not welcomed before the revocation".into());
    }
    let mut socket = open_person(&fixture, &person, NOW_SECONDS, 100, 140).await?;
    let operation = fresh_request_id(NOW_SECONDS)?;
    match case {
        RevokeCallCase::Revokes | RevokeCallCase::RevokesAtFactorLimit => {
            expect(
                revoke(&mut socket, organization, &operation, enrollment, 1).await?,
                Answer::Revoked {},
            )?;
            expect_revoked_close(&mut machine, "the open machine link").await?;
            // The caller may have lost the first answer. Reusing its audit key
            // must not insert another change record or hit a uniqueness error.
            expect(
                revoke(&mut socket, organization, &operation, enrollment, 3).await?,
                Answer::AlreadyEnded {},
            )?;
            let repeat = fresh_request_id(NOW_SECONDS)?;
            expect(
                revoke(&mut socket, organization, &repeat, enrollment, 2).await?,
                Answer::AlreadyEnded {},
            )?;
            let mut reconnect =
                dial(fixture.client, fixture.machine_url, fixture.machine_token).await?;
            expect_revoked_close(&mut reconnect, "a reconnect after the revocation").await?;
        }
        RevokeCallCase::NoPermission
        | RevokeCallCase::MissingFactor
        | RevokeCallCase::PastFactorLimit => {
            let reason = match case {
                RevokeCallCase::NoPermission => Refusal::NotPermitted {},
                RevokeCallCase::MissingFactor
                | RevokeCallCase::PastFactorLimit
                | RevokeCallCase::Revokes
                | RevokeCallCase::RevokesAtFactorLimit
                | RevokeCallCase::UnknownEnrollment
                | RevokeCallCase::OtherOrganization => Refusal::SecondFactorRequired {
                    within_seconds: NonZeroU32::new(3_600).ok_or("factor window")?,
                },
            };
            expect(
                revoke(&mut socket, organization, &operation, enrollment, 1).await?,
                Answer::Refused { reason },
            )?;
            expect_pong(&mut machine).await?;
        }
        RevokeCallCase::UnknownEnrollment => {
            expect(
                revoke(&mut socket, organization, &operation, UNKNOWN_ENROLLMENT, 1).await?,
                Answer::NotFound {},
            )?;
            expect_pong(&mut machine).await?;
        }
        RevokeCallCase::OtherOrganization => {
            let other = "019f0000-0000-7000-8000-00000000c800";
            let refused = call(&mut socket, other, &operation, enrollment, 1).await?;
            if refused
                != (TypedCallResult::Refused {
                    reason: LinkCallRefusal::WrongTarget,
                })
            {
                return Err(
                    format!("another organization's revoke was not refused: {refused:?}").into(),
                );
            }
            expect_pong(&mut machine).await?;
        }
    }
    Ok(operation)
}

/// One permitted revoke whose operation id the person chose, such as an id
/// another enrollment's own transitions key their audit records by.
pub async fn revoke_with_chosen_operation_id(
    fixture: PersonLinkFixture<'_>,
    enrollment: &str,
    operation: &str,
    post: impl AsyncFn(&str, &Value, Vec<(&'static str, String)>) -> Result<(u16, Vec<u8>)>,
) -> Result<Answer> {
    install_floors(fixture.organization, &post).await?;
    let mut person = Person::owner(fixture.organization, NOW_SECONDS)?;
    person.permissions.push("machine:revoke".to_owned());
    let mut socket = open_person(&fixture, &person, NOW_SECONDS, 100, 140).await?;
    revoke(&mut socket, fixture.organization, operation, enrollment, 1).await
}

/// One revoke by `person` on a fresh person link whose token is issued at
/// `now`, the host's injected clock in seconds.
pub async fn revoke_on_person_link(
    client: &reqwest::Client,
    person_url: &str,
    person: &Person,
    now: i64,
    enrollment: &str,
    operation: &str,
) -> Result<Answer> {
    let mut socket = dial(
        client,
        person_url,
        &person_link_bearer(person, now, 100, 140)?,
    )
    .await?;
    revoke(&mut socket, &person.organization, operation, enrollment, 1).await
}

/// A store fault a host arms just before the person's revoke reaches central.
#[derive(Clone, Copy, Debug)]
pub enum RevokeStoreFault {
    /// The revocation commits, then its engine alarm fails to publish: the
    /// machine's links still close, and the person is not told it rolled back.
    PublicationFailsAfterCommit,
    /// The approval transaction fails after its writes and rolls back: the
    /// person is told `CentralFault` and the machine stays connected.
    ApprovalFailsBeforeCommit,
}

impl RevokeStoreFault {
    #[must_use]
    pub const fn stored(self) -> RevocationStored {
        match self {
            Self::PublicationFailsAfterCommit => RevocationStored::Committed,
            Self::ApprovalFailsBeforeCommit => RevocationStored::Unchanged,
        }
    }
}

/// The close code a host sends when central fails under a person call.
const PERSON_LINK_CENTRAL_ERROR: u16 = 1011;

/// One permitted revoke with `arm_fault` run just before it is sent. Returns
/// the operation id of that revoke, for the audit readback.
pub async fn check_machine_revoke_with_store_fault(
    fixture: PersonLinkFixture<'_>,
    enrollment: &str,
    fault: RevokeStoreFault,
    post: impl AsyncFn(&str, &Value, Vec<(&'static str, String)>) -> Result<(u16, Vec<u8>)>,
    arm_fault: impl AsyncFn() -> Result<()>,
) -> Result<String> {
    let organization = fixture.organization;
    install_floors(organization, &post).await?;
    let mut person = Person::owner(organization, NOW_SECONDS)?;
    person.permissions.push("machine:revoke".to_owned());
    let mut machine = dial(fixture.client, fixture.machine_url, fixture.machine_token).await?;
    if !matches!(
        read_wire(&mut machine, "machine Welcome").await?,
        LinkFrame::Data(DataFrame::Welcome { .. })
    ) {
        return Err("the enrolled machine was not welcomed before the revocation".into());
    }
    let mut socket = open_person(&fixture, &person, NOW_SECONDS, 100, 140).await?;
    let operation = fresh_request_id(NOW_SECONDS)?;
    arm_fault().await?;
    send_revoke(&mut socket, organization, &operation, enrollment, 1).await?;
    match fault {
        RevokeStoreFault::PublicationFailsAfterCommit => {
            // No answer at all: an answer of CentralFault would claim a rollback.
            let frame = read(&mut socket, "person link close after a committed revoke").await?;
            if !matches!(frame, Message::Close { code, .. }
                if u16::from(code) == PERSON_LINK_CENTRAL_ERROR)
            {
                return Err(format!(
                    "a committed revoke whose alarm did not publish must close the person \
                     link unanswered, got {frame:?}"
                )
                .into());
            }
            expect_revoked_close(&mut machine, "the open machine link").await?;
            // The person repeats the same command with the same operation id.
            let mut retry = open_person(&fixture, &person, NOW_SECONDS, 100, 140).await?;
            expect(
                revoke(&mut retry, organization, &operation, enrollment, 2).await?,
                Answer::AlreadyEnded {},
            )?;
            let mut reconnect =
                dial(fixture.client, fixture.machine_url, fixture.machine_token).await?;
            expect_revoked_close(&mut reconnect, "a reconnect after the revocation").await?;
        }
        RevokeStoreFault::ApprovalFailsBeforeCommit => {
            let refused = receive_call_result(&mut socket, 1).await?;
            if refused
                != (TypedCallResult::Refused {
                    reason: LinkCallRefusal::CentralFault,
                })
            {
                return Err(format!(
                    "a rolled-back revoke must answer CentralFault, got {refused:?}"
                )
                .into());
            }
            expect_pong(&mut machine).await?;
        }
    }
    Ok(operation)
}

async fn expect_revoked_close(machine: &mut WebSocket, label: &str) -> Result<()> {
    let frame = read(machine, "machine link close after revocation").await?;
    if !matches!(frame, Message::Close { code, .. }
        if MachineLinkCloseCode::from_code(code.into()) == Some(MachineLinkCloseCode::Revoked))
    {
        return Err(format!("{label} must close with Revoked, got {frame:?}").into());
    }
    Ok(())
}

pub(super) async fn revoke(
    socket: &mut WebSocket,
    organization: &str,
    operation: &str,
    enrollment: &str,
    serial: u16,
) -> Result<Answer> {
    let TypedCallResult::Answered { reply } =
        call(socket, organization, operation, enrollment, serial).await?
    else {
        return Err("revoke failed at the link boundary".into());
    };
    let answer =
        RevokeOrganizationMachineEnrollmentRpc::take_reply(reply).ok_or("wrong typed reply")?;
    if answer.target.as_str() != organization {
        return Err("revoke organization changed in the reply".into());
    }
    Ok(answer.body)
}

async fn call(
    socket: &mut WebSocket,
    organization: &str,
    operation: &str,
    enrollment: &str,
    serial: u16,
) -> Result<TypedCallResult<CentralCallReply>> {
    send_revoke(socket, organization, operation, enrollment, serial).await?;
    receive_call_result(socket, serial).await
}

async fn send_revoke(
    socket: &mut WebSocket,
    organization: &str,
    operation: &str,
    enrollment: &str,
    serial: u16,
) -> Result<()> {
    send_frame(
        socket,
        LinkFrame::Data(DataFrame::CallCentral {
            correlation_id: correlation(serial)?,
            request: Box::new(RevokeOrganizationMachineEnrollmentRpc::request(Envelope {
                target: organization.to_owned().try_into()?,
                body: RevokeOrganizationMachineEnrollment {
                    operation_id: operation.parse()?,
                    enrollment_id: enrollment.to_owned().try_into()?,
                },
            })),
        }),
    )
    .await
}

async fn receive_call_result(
    socket: &mut WebSocket,
    serial: u16,
) -> Result<TypedCallResult<CentralCallReply>> {
    let id = correlation(serial)?;
    let LinkFrame::Data(DataFrame::CentralCallReply {
        correlation_id,
        result,
    }) = read_wire(socket, "typed revoke response").await?
    else {
        return Err("revoke did not return a typed response".into());
    };
    if id != correlation_id {
        return Err("revoke correlation changed".into());
    }
    Ok(*result)
}

fn expect(answer: Answer, expected: Answer) -> Result<()> {
    if answer != expected {
        return Err(format!("expected revoke answer {expected:?}, got {answer:?}").into());
    }
    Ok(())
}

/// What a case leaves in the store for the readback and audit oracles.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RevocationStored {
    /// The revocation committed once, for the acting person.
    Committed,
    /// The enrollment row and the change records are as they were.
    Unchanged,
}

impl RevokeCallCase {
    #[must_use]
    pub const fn stored(self) -> RevocationStored {
        match self {
            Self::Revokes | Self::RevokesAtFactorLimit => RevocationStored::Committed,
            Self::NoPermission
            | Self::MissingFactor
            | Self::PastFactorLimit
            | Self::UnknownEnrollment
            | Self::OtherOrganization => RevocationStored::Unchanged,
        }
    }
}

/// Each host reads this for the fixture enrollment before and after the case,
/// binding the acting person's id then the enrollment id.
pub const REVOCATION_READBACK: &str = "SELECT m.state,(SELECT json_group_array(workspace_id) FROM (SELECT workspace_id FROM login_machine_allowances WHERE machine_id=m.machine_id AND state='active' ORDER BY allowance_id)),m.enrollment_generation,a.state,a.end_reason,a.permission_checked,(SELECT COUNT(*) FROM signin_change_records WHERE kind='machineRevoked' AND target_id=a.approval_id AND actor_person_id=? AND permission_checked='machine:revoke'),(SELECT COUNT(*) FROM signin_change_records) FROM login_machine_approvals a JOIN login_machines m USING(machine_id) WHERE a.approval_id=?";

/// A revocation ends the machine, withdraws every allowance, bumps the
/// enrollment generation and writes one audit record for the acting person.
/// Every other case leaves the same row unchanged, including the total
/// number of change records in the organization.
pub fn check_revocation_readback(
    stored: RevocationStored,
    before: &[Vec<central_storage::SqlValue>],
    after: &[Vec<central_storage::SqlValue>],
) -> Result<()> {
    use central_storage::SqlValue;
    if stored == RevocationStored::Unchanged {
        if before != after {
            return Err(
                format!("a refused revoke changed the store: {before:?} -> {after:?}").into(),
            );
        }
        return Ok(());
    }
    let [row] = before else {
        return Err("the fixture enrollment was not read before the revocation".into());
    };
    let (Some(SqlValue::Text(active)), Some(SqlValue::Integer(records))) = (row.get(1), row.get(7))
    else {
        return Err("the revocation readback is missing its allowance or record columns".into());
    };
    let allowances = serde_json::from_str::<Vec<String>>(active)?.len();
    let records_after = i64::from(*records) + 1 + i64::try_from(allowances)?;
    let expected = vec![vec![
        SqlValue::Text("revoked".into()),
        SqlValue::Text("[]".into()),
        SqlValue::Integer(2.try_into()?),
        SqlValue::Text("ended".into()),
        SqlValue::Text("owner".into()),
        SqlValue::Text("machine:enroll".into()),
        SqlValue::Integer(1.try_into()?),
        SqlValue::Integer(records_after.try_into()?),
    ]];
    if after != expected {
        return Err(format!("revocation must commit once for the acting person: {after:?}").into());
    }
    Ok(())
}

/// Every change record the acting person wrote with `machine:revoke`, bound
/// to the person's id.
pub const REVOCATION_AUDIT: &str = "SELECT request_id,kind,target_id,workspace_id,allowance_state FROM signin_change_records WHERE actor_person_id=? AND permission_checked='machine:revoke' ORDER BY request_id";

/// A revocation writes one `machineRevoked` record for the enrollment and one
/// withdrawn `machineAllowanceChanged` record for each allowance that was
/// active before, each keyed by the submitted operation id under the
/// `personLink:` scope. A refusal writes
/// none.
pub fn check_revocation_audit(
    stored: RevocationStored,
    operation: &str,
    enrollment: &str,
    machine: &str,
    before: &[Vec<central_storage::SqlValue>],
    audit: &[Vec<central_storage::SqlValue>],
) -> Result<()> {
    use central_storage::SqlValue;
    if stored == RevocationStored::Unchanged {
        if !audit.is_empty() {
            return Err(format!("a refused revoke wrote change records: {audit:?}").into());
        }
        return Ok(());
    }
    let [row] = before else {
        return Err("the fixture enrollment was not read before the revocation".into());
    };
    let Some(SqlValue::Text(active)) = row.get(1) else {
        return Err("the active allowances were not read before the revocation".into());
    };
    let workspaces: Vec<String> = serde_json::from_str(active)?;
    if workspaces.is_empty() {
        return Err("the fixture machine held no allowance to withdraw".into());
    }
    let mut expected = vec![vec![
        SqlValue::Text(format!(
            "personLink:{operation}:machineRevoked:{enrollment}"
        )),
        SqlValue::Text("machineRevoked".into()),
        SqlValue::Text(enrollment.to_owned()),
        SqlValue::Null,
        SqlValue::Null,
    ]];
    expected.extend(workspaces.iter().map(|workspace| {
        vec![
            SqlValue::Text(format!(
                "personLink:{operation}:machineAllowanceChanged:{workspace}"
            )),
            SqlValue::Text("machineAllowanceChanged".into()),
            SqlValue::Text(machine.to_owned()),
            SqlValue::Text(workspace.clone()),
            SqlValue::Text("withdrawn".into()),
        ]
    }));
    // The readback orders by request id.
    expected.sort_by_key(|row| match row.first() {
        Some(SqlValue::Text(request)) => request.clone(),
        _ => String::new(),
    });
    if audit != expected.as_slice() {
        return Err(format!("unexpected revocation change records: {audit:?}").into());
    }
    Ok(())
}

/// The workspace the seeded machine is allowed into before a revocation.
pub const REVOKED_MACHINE_WORKSPACE: &str = "019f0000-0000-7000-8000-00000000c9a1";

/// Gives the fixture machine one active allowance so the revocation has an
/// allowance to withdraw. Run it before the first readback.
#[must_use]
pub fn revocation_allowance_seed(machine_id: &str) -> central_storage::StatementBatch {
    use central_storage::{
        AlarmUpdate, GuardedStatement, RowExpectation, SqlValue, Statement, StatementBatch,
    };
    StatementBatch {
        statements: vec![
            GuardedStatement {
                statement: Statement {
                    sql: "INSERT INTO directory_workspaces(workspace_id,name,description,state,created_at,updated_at) VALUES (?1,'Revoked machine workspace','','active','1970-01-01T00:00:00Z','1970-01-01T00:00:00Z')",
                    args: vec![SqlValue::Text(REVOKED_MACHINE_WORKSPACE.to_owned())],
                },
                expect: RowExpectation::Exactly(1),
            },
            GuardedStatement {
                statement: Statement {
                    sql: crate::REPLACE_FIXTURE_ALLOWANCES_SQL,
                    args: vec![
                        SqlValue::Text(format!("[\"{REVOKED_MACHINE_WORKSPACE}\"]")),
                        SqlValue::Text(machine_id.to_owned()),
                    ],
                },
                expect: RowExpectation::Exactly(1),
            },
        ],
        alarm: AlarmUpdate::Unchanged,
    }
}
