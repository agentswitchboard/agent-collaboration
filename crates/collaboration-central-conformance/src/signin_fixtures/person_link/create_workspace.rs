//! Create through the real person socket; a replay serves the request log's retained answer.

use super::{
    NOW_SECONDS, Person, PersonLinkFixture, correlation, fresh_request_id, install_floors,
    open_person, read_wire, send_frame,
};
use crate::ConformanceResult as Result;
use central_link_protocol::{
    CentralLinkRpc, DataFrame, LinkFrame, TypedCallResult,
    person_link_rpc::{
        CreateOrganizationWorkspace, CreateOrganizationWorkspaceRefusal as Refusal,
        CreateOrganizationWorkspaceResult as Answer, CreateOrganizationWorkspaceRpc,
    },
};
use fleet_rpc::Envelope;
use reqwest_websocket::WebSocket;
use serde_json::{Value, json};

use std::{num::NonZeroU32, time::Duration};

#[derive(Clone, Copy)]
pub enum CreateCallCase {
    AtFactorTime,
    AtTwentyMinutes,
    AtFactorLimit,
    PastFactorLimit,
    MissingFactor,
    FutureFactor,
    NoPermission,
    DuplicateName,
    ChangedOperation,
    RetainedReplay,
}

pub async fn check_workspace_create(
    fixture: PersonLinkFixture<'_>,
    case: CreateCallCase,
    post: impl AsyncFn(&str, &Value, Vec<(&'static str, String)>) -> Result<(u16, Vec<u8>)>,
    advance: impl AsyncFn(Duration) -> Result<()>,
) -> Result<()> {
    let organization = fixture.organization;
    install_floors(organization, &post).await?;
    let mut person = Person::owner(organization, NOW_SECONDS)?;
    person.second_factor_at = match case {
        CreateCallCase::AtFactorTime => Some(NOW_SECONDS),
        CreateCallCase::AtTwentyMinutes => Some(NOW_SECONDS - 1_200),
        CreateCallCase::AtFactorLimit | CreateCallCase::PastFactorLimit => {
            Some(NOW_SECONDS - 3_600)
        }
        CreateCallCase::MissingFactor => None,
        CreateCallCase::FutureFactor => Some(NOW_SECONDS + 1),
        CreateCallCase::NoPermission
        | CreateCallCase::DuplicateName
        | CreateCallCase::ChangedOperation
        | CreateCallCase::RetainedReplay => person.second_factor_at,
    };
    if matches!(case, CreateCallCase::NoPermission) {
        person
            .permissions
            .retain(|permission| permission != "workspace:create");
    }
    let mut socket = open_person(&fixture, &person, NOW_SECONDS, 100, 140).await?;
    let operation = fresh_request_id(NOW_SECONDS)?;
    let name = "Workspace from the person link";
    match case {
        CreateCallCase::AtFactorTime
        | CreateCallCase::AtTwentyMinutes
        | CreateCallCase::AtFactorLimit => {
            let socket_reply = create(&mut socket, organization, &operation, name, 1).await?;
            expect_created(&socket_reply, &operation, name)?;
        }
        CreateCallCase::PastFactorLimit
        | CreateCallCase::MissingFactor
        | CreateCallCase::FutureFactor => {
            if matches!(case, CreateCallCase::PastFactorLimit) {
                advance(Duration::from_millis(1)).await?;
            }
            expect_refusal(
                create(&mut socket, organization, &operation, name, 1).await?,
                Refusal::SecondFactorRequired {
                    within_seconds: NonZeroU32::new(3_600).ok_or("factor window")?,
                },
            )?;
        }
        CreateCallCase::NoPermission => expect_refusal(
            create(&mut socket, organization, &operation, name, 1).await?,
            Refusal::NotPermitted {},
        )?,
        CreateCallCase::DuplicateName => {
            let existing = fresh_request_id(NOW_SECONDS)?;
            expect_created(
                &create(&mut socket, organization, &existing, name, 1).await?,
                &existing,
                name,
            )?;
            expect_refusal(
                create(&mut socket, organization, &operation, name, 2).await?,
                Refusal::NameInUse {},
            )?;
            // The replay is answered from the request log's retained refusal.
            expect_refusal(
                create(&mut socket, organization, &operation, name, 3).await?,
                Refusal::NameInUse {},
            )?;
        }
        CreateCallCase::ChangedOperation => {
            expect_created(
                &create(&mut socket, organization, &operation, name, 1).await?,
                &operation,
                name,
            )?;
            expect_refusal(
                create(
                    &mut socket,
                    organization,
                    &operation,
                    "A different workspace name",
                    2,
                )
                .await?,
                Refusal::Conflict {},
            )?;
        }
        CreateCallCase::RetainedReplay => {
            let first = create(&mut socket, organization, &operation, name, 1).await?;
            expect_created(&first, &operation, name)?;
            let repeat = create(&mut socket, organization, &operation, name, 2).await?;
            if first != repeat {
                return Err(
                    format!("socket replay changed its retained answer: {repeat:?}").into(),
                );
            }
            let mut reconnected = open_person(&fixture, &person, NOW_SECONDS, 100, 140).await?;
            let later = create(&mut reconnected, organization, &operation, name, 1).await?;
            if first != later {
                return Err(format!(
                    "a replay on a new link changed the retained answer: {later:?}"
                )
                .into());
            }
        }
    }
    Ok(())
}

/// One typed create on an open person link, answered under correlation `serial`.
pub async fn create(
    socket: &mut WebSocket,
    organization: &str,
    operation: &str,
    name: &str,
    serial: u16,
) -> Result<Answer> {
    let id = correlation(serial)?;
    send_frame(
        socket,
        LinkFrame::Data(DataFrame::CallCentral {
            correlation_id: id.clone(),
            request: Box::new(CreateOrganizationWorkspaceRpc::request(Envelope {
                target: organization.to_owned().try_into()?,
                body: CreateOrganizationWorkspace {
                    operation_id: operation.parse()?,
                    name: name.to_owned().try_into()?,
                    description: String::new().try_into()?,
                },
            })),
        }),
    )
    .await?;
    let LinkFrame::Data(DataFrame::CentralCallReply {
        correlation_id,
        result,
    }) = read_wire(socket, "typed create response").await?
    else {
        return Err("create did not return a typed response".into());
    };
    if id != correlation_id {
        return Err("create correlation changed".into());
    }
    let TypedCallResult::Answered { reply } = *result else {
        return Err(format!("create failed at the link boundary: {result:?}").into());
    };
    let answer = CreateOrganizationWorkspaceRpc::take_reply(reply).ok_or("wrong typed reply")?;
    if answer.target.as_str() != organization {
        return Err("create organization changed in the reply".into());
    }
    Ok(answer.body)
}

pub(super) fn expect_created(reply: &Answer, operation: &str, name: &str) -> Result<()> {
    let expected = json!({"result":"created","workspace":{
        "workspaceId":operation,"name":name,"description":"","state":"active",
    }});
    if serde_json::to_value(reply)? != expected {
        return Err(format!("expected the created workspace {operation}, got {reply:?}").into());
    }
    Ok(())
}

fn expect_refusal(reply: Answer, reason: Refusal) -> Result<()> {
    if reply != (Answer::Refused { reason }) {
        return Err(format!("expected create refusal {reason:?}, got {reply:?}").into());
    }
    Ok(())
}
