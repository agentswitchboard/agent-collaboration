//! A person ends a machine's enrollment on the real person socket, and the
//! machine's own link observes it.

use super::{
    NOW_SECONDS, Person, PersonLinkFixture, correlation, dial, expect_pong, fresh_request_id,
    install_floors, open_person, read, read_wire, send_frame,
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
    /// A factor exactly at the 900 second window still permits the revocation.
    RevokesAtFactorLimit,
    /// Only `machine:enroll`, the permission that granted the enrollment.
    NoPermission,
    MissingFactor,
    PastFactorLimit,
    UnknownEnrollment,
    OtherOrganization,
}

pub async fn check_machine_revoke(
    fixture: PersonLinkFixture<'_>,
    enrollment: &str,
    case: RevokeCallCase,
    post: impl AsyncFn(&str, &Value, Vec<(&'static str, String)>) -> Result<(u16, Vec<u8>)>,
) -> Result<()> {
    let organization = fixture.organization;
    install_floors(organization, &post).await?;
    let mut person = Person::owner(organization, NOW_SECONDS)?;
    person.permissions.push("machine:revoke".to_owned());
    match case {
        RevokeCallCase::NoPermission => person.permissions = vec!["machine:enroll".to_owned()],
        RevokeCallCase::MissingFactor => person.second_factor_at = None,
        RevokeCallCase::RevokesAtFactorLimit => person.second_factor_at = Some(NOW_SECONDS - 900),
        RevokeCallCase::PastFactorLimit => person.second_factor_at = Some(NOW_SECONDS - 901),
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
                    within_seconds: NonZeroU32::new(900).ok_or("factor window")?,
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
    Ok(())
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

async fn revoke(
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
    let id = correlation(serial)?;
    send_frame(
        socket,
        LinkFrame::Data(DataFrame::CallCentral {
            correlation_id: id.clone(),
            request: Box::new(RevokeOrganizationMachineEnrollmentRpc::request(Envelope {
                target: organization.to_owned().try_into()?,
                body: RevokeOrganizationMachineEnrollment {
                    operation_id: operation.parse()?,
                    enrollment_id: enrollment.to_owned().try_into()?,
                },
            })),
        }),
    )
    .await?;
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

impl RevokeCallCase {
    #[must_use]
    pub const fn revokes(self) -> bool {
        matches!(self, Self::Revokes | Self::RevokesAtFactorLimit)
    }
}

/// Each host reads this for the fixture enrollment before and after the case,
/// binding the acting person's id then the enrollment id.
pub const REVOCATION_READBACK: &str = "SELECT m.state,(SELECT json_group_array(workspace_id) FROM (SELECT workspace_id FROM login_machine_allowances WHERE machine_id=m.machine_id AND state='active' ORDER BY allowance_id)),m.enrollment_generation,a.state,a.end_reason,a.permission_checked,(SELECT COUNT(*) FROM signin_change_records WHERE kind='machineRevoked' AND target_id=a.approval_id AND actor_person_id=? AND permission_checked='machine:revoke') FROM login_machine_approvals a JOIN login_machines m USING(machine_id) WHERE a.approval_id=?";

/// A revocation ends the machine, withdraws every allowance, bumps the
/// enrollment generation and writes one audit record for the acting person.
/// Every other case leaves the same row unchanged.
pub fn check_revocation_readback(
    case: RevokeCallCase,
    before: &[Vec<central_storage::SqlValue>],
    after: &[Vec<central_storage::SqlValue>],
) -> Result<()> {
    use central_storage::SqlValue;
    if !case.revokes() {
        if before != after {
            return Err(
                format!("a refused revoke changed the store: {before:?} -> {after:?}").into(),
            );
        }
        return Ok(());
    }
    let expected = vec![vec![
        SqlValue::Text("revoked".into()),
        SqlValue::Text("[]".into()),
        SqlValue::Integer(2.try_into()?),
        SqlValue::Text("ended".into()),
        SqlValue::Text("owner".into()),
        SqlValue::Text("machine:enroll".into()),
        SqlValue::Integer(1.try_into()?),
    ]];
    if after != expected {
        return Err(format!("revocation must commit once for the acting person: {after:?}").into());
    }
    Ok(())
}
