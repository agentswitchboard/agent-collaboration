//! The live session switch through an enrolled socket and its owning store.
use central_link_protocol::{
    CentralLinkRpc, DataFrame, LinkFrame, LinkRequest, ReplyPayload, RequestPayload,
    RequestRefusal, RequestScope, RequestStatusAnswer, RequestStatusQuery, SessionRequestProof,
    session_lifecycle_rpc::EndFleetSessionRpc,
};
use central_storage::{ReadOutcome, SqlValue, Statement, StoreFailure};
use fleet_identity_protocol::{
    EndFleetSession, EndFleetSessionReply, EndSessionTarget, OrganizationId, RouterEndCause,
};
use reqwest_websocket::WebSocket;
use workspace_ids::{MachineId, RequestId, SessionRef};
use workspace_model::{
    Caller, RefusalReason, Timestamp,
    central_mail::{
        CentralMailAnswer, CentralMailOperation, CentralMailRefusal, CentralMailRequest,
        CentralMailResult, MessageDelivery,
    },
};

use crate::{
    ConformanceResult as Result,
    approval_link_scenarios::{receive_frame, send_frame},
    machine_link_boundary::mail_fixture_correlation,
    session_link_scenarios::{answer, register_session},
};

pub async fn check_live_session_admission(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    machine: MachineId,
    now: Timestamp,
    mut read: impl AsyncFnMut(Statement) -> std::result::Result<ReadOutcome, StoreFailure>,
) -> Result<()> {
    let sender = bind(socket, organization, &machine, "admission-sender").await?;
    let recipient = bind(socket, organization, &machine, "admission-recipient").await?;
    let unknown = SessionRef {
        machine_id: machine,
        session_id: "admission-unbound".parse()?,
    };
    let foreign = SessionRef {
        machine_id: "019f0000-0000-7000-8000-00000000e701".parse()?,
        session_id: sender.0.session_id.clone(),
    };
    let first = send_request(0xe701, &recipient.0, now)?;
    let wrong_proof = SessionRequestProof {
        central_session_id: sender.1.central_session_id.clone(),
        secret: recipient.1.secret.clone(),
    };

    for (key, caller, proof, refusal) in [
        (0xe711, &unknown, None, RefusalReason::NoSessionSecret),
        (
            0xe71c,
            &foreign,
            Some(&sender.1),
            RefusalReason::NoSuchSession,
        ),
        (
            0xe712,
            &unknown,
            Some(&sender.1),
            RefusalReason::NoSuchSession,
        ),
        (
            0xe713,
            &sender.0,
            Some(&wrong_proof),
            RefusalReason::WrongSessionSecret,
        ),
    ] {
        let actual = write(socket, key, caller, proof, &first).await?;
        assert_eq!(
            actual,
            CentralMailResult::Refused(CentralMailRefusal::Workspace(refusal))
        );
        assert!(read(retained(&first.request_id)).await?.rows.is_empty());
        assert!(read(messages()).await?.rows.is_empty());
    }

    let accepted = write(socket, 0xe714, &sender.0, Some(&sender.1), &first).await?;
    let CentralMailResult::Done(CentralMailAnswer::Queued { ref message_id }) = accepted else {
        return Err(
            format!("first send to the registered recipient was refused: {accepted:?}").into(),
        );
    };
    assert_eq!(
        read(messages()).await?.rows,
        vec![vec![SqlValue::Text(message_id.to_string())]]
    );
    assert_eq!(
        read(retained(&first.request_id)).await?.rows,
        vec![vec![SqlValue::Text(
            sender.1.central_session_id.to_string()
        )]]
    );
    assert_eq!(
        write(socket, 0xe715, &sender.0, None, &first).await?,
        CentralMailResult::Refused(CentralMailRefusal::Workspace(
            RefusalReason::NoSessionSecret
        ))
    );
    assert_eq!(
        status(socket, 0xe716, &sender.0, None, &first.request_id).await?,
        RequestStatusAnswer::Refused(RequestRefusal::Workspace(RefusalReason::NoSessionSecret))
    );
    assert_eq!(
        write(socket, 0xe71d, &sender.0, Some(&wrong_proof), &first).await?,
        CentralMailResult::Refused(CentralMailRefusal::Workspace(
            RefusalReason::WrongSessionSecret
        ))
    );
    assert_eq!(
        status(
            socket,
            0xe71e,
            &sender.0,
            Some(&wrong_proof),
            &first.request_id
        )
        .await?,
        RequestStatusAnswer::Refused(RequestRefusal::Workspace(RefusalReason::WrongSessionSecret))
    );
    assert_eq!(
        status(
            socket,
            0xe717,
            &sender.0,
            Some(&sender.1),
            &first.request_id
        )
        .await?,
        RequestStatusAnswer::Answered(ReplyPayload::Mail(accepted.clone()))
    );

    let unbound_send = send_request(0xe702, &unknown, now)?;
    assert_eq!(
        write(socket, 0xe718, &sender.0, Some(&sender.1), &unbound_send).await?,
        CentralMailResult::Refused(CentralMailRefusal::UnknownSession { target: unknown })
    );
    assert!(
        read(retained(&unbound_send.request_id))
            .await?
            .rows
            .is_empty()
    );

    end(socket, organization, &recipient.1).await?;
    let after_end = send_request(0xe703, &recipient.0, now)?;
    assert_eq!(
        write(socket, 0xe719, &sender.0, Some(&sender.1), &after_end).await?,
        CentralMailResult::Refused(CentralMailRefusal::RecipientSessionEnded {
            target: recipient.0
        })
    );
    assert!(read(retained(&after_end.request_id)).await?.rows.is_empty());
    assert_eq!(
        write(socket, 0xe71a, &sender.0, Some(&sender.1), &first).await?,
        accepted
    );
    assert_eq!(
        read(messages()).await?.rows,
        vec![vec![SqlValue::Text(message_id.to_string())]]
    );

    end(socket, organization, &sender.1).await?;
    assert_eq!(
        status(
            socket,
            0xe71b,
            &sender.0,
            Some(&sender.1),
            &first.request_id
        )
        .await?,
        RequestStatusAnswer::Refused(RequestRefusal::Workspace(RefusalReason::SessionEnded))
    );
    Ok(())
}

pub(crate) async fn bind(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    machine: &MachineId,
    name: &str,
) -> Result<(SessionRef, SessionRequestProof)> {
    let (central_session_id, secret) = register_session(socket, organization, name).await?;
    Ok((
        SessionRef {
            machine_id: machine.clone(),
            session_id: name.parse()?,
        },
        SessionRequestProof {
            central_session_id,
            secret,
        },
    ))
}

pub(crate) async fn end(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    proof: &SessionRequestProof,
) -> Result<()> {
    let correlation_id = mail_fixture_correlation(0xe731)?;
    send_frame(
        socket,
        LinkFrame::Data(DataFrame::CallCentral {
            correlation_id: correlation_id.clone(),
            request: Box::new(EndFleetSessionRpc::request(fleet_rpc::Envelope {
                target: organization.clone(),
                body: EndFleetSession {
                    target: EndSessionTarget::CentralId {
                        session_id: proof.central_session_id.clone(),
                    },
                    cause: RouterEndCause::EndedForGood {},
                },
            })),
        }),
    )
    .await?;
    let DataFrame::CentralCallReply {
        correlation_id: returned,
        result,
    } = receive_request_answer(socket).await?
    else {
        return Err("expected the recipient End reply".into());
    };
    assert_eq!(returned, correlation_id);
    assert!(matches!(
        answer::<EndFleetSessionRpc>(*result, organization)?,
        EndFleetSessionReply::Settled { .. }
    ));
    Ok(())
}

pub(crate) fn send_request(
    key: u32,
    recipient: &SessionRef,
    sent_at: Timestamp,
) -> Result<CentralMailRequest> {
    Ok(CentralMailRequest {
        request_id: String::from(mail_fixture_correlation(key)?).parse()?,
        operation: CentralMailOperation::SendMessage {
            to: recipient.clone(),
            body: "session admission conformance".to_owned().try_into()?,
            delivery: MessageDelivery::Queue,
            reply_to: None,
            sent_at,
        },
    })
}

pub(crate) async fn write(
    socket: &mut WebSocket,
    key: u32,
    caller: &SessionRef,
    proof: Option<&SessionRequestProof>,
    body: &CentralMailRequest,
) -> Result<CentralMailResult> {
    let correlation_id = mail_fixture_correlation(key)?;
    let mut request = LinkRequest::new(
        correlation_id.clone(),
        Caller::Session(caller.clone()),
        RequestPayload::Mail(body.clone()),
    )?;
    if let Some(proof) = proof {
        request = request.with_session_proof(proof.clone());
    }
    send_frame(
        socket,
        LinkFrame::Data(DataFrame::Request {
            request: Box::new(request),
        }),
    )
    .await?;
    let DataFrame::Reply {
        correlation_id: actual,
        result,
    } = receive_request_answer(socket).await?
    else {
        return Err("expected the direct send reply".into());
    };
    assert_eq!(actual, correlation_id);
    let ReplyPayload::Mail(result) = *result else {
        return Err("expected a mail result".into());
    };
    Ok(result)
}

async fn status(
    socket: &mut WebSocket,
    key: u32,
    caller: &SessionRef,
    proof: Option<&SessionRequestProof>,
    request_id: &RequestId,
) -> Result<RequestStatusAnswer> {
    let correlation_id = mail_fixture_correlation(key)?;
    send_frame(
        socket,
        LinkFrame::Data(DataFrame::RequestStatus {
            correlation_id: correlation_id.clone(),
            caller: Caller::Session(caller.clone()),
            session_proof: proof.cloned(),
            query: RequestStatusQuery {
                request_id: request_id.clone(),
                scope: RequestScope::Organization,
            },
        }),
    )
    .await?;
    let DataFrame::RequestStatusReply {
        correlation_id: actual,
        result,
    } = receive_request_answer(socket).await?
    else {
        return Err("expected the retained request status reply".into());
    };
    assert_eq!(actual, correlation_id);
    Ok(*result)
}

pub(crate) async fn receive_request_answer(socket: &mut WebSocket) -> Result<DataFrame> {
    for _ in 0..4 {
        match receive_frame(socket).await? {
            LinkFrame::Data(DataFrame::Deliver { .. }) => continue,
            LinkFrame::Data(frame) => return Ok(frame),
            _ => return Err("expected a request-reply frame".into()),
        }
    }
    Err("unexpected delivery traffic before request reply".into())
}

fn retained(request: &RequestId) -> Statement {
    Statement {
        sql: "SELECT caller FROM runtime_request_log WHERE request_id = ?",
        args: vec![SqlValue::Text(request.to_string())],
    }
}

fn messages() -> Statement {
    Statement {
        sql: "SELECT message_id FROM mail_messages ORDER BY message_id",
        args: vec![],
    }
}
