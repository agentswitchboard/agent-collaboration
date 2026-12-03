//! Force both Send/End orders through different enrolled sockets.
use central_storage::{ReadOutcome, SqlValue, Statement, StoreFailure};
use fleet_identity_protocol::OrganizationId;
use reqwest_websocket::WebSocket;
use workspace_ids::SessionRef;
use workspace_model::{
    Timestamp,
    central_mail::{CentralMailAnswer, CentralMailRefusal, CentralMailResult},
};

use crate::{
    ConformanceResult as Result,
    session_admission_scenarios::{bind, end, send_request, write},
};

#[derive(Clone, Copy)]
pub enum SendEndOrder {
    SendFirst,
    EndFirst,
}

pub enum RaceFence {
    Arm,
    Wait,
    Release,
}

pub struct RaceSessionSocket<'link> {
    pub socket: &'link mut WebSocket,
    pub address: SessionRef,
}

pub async fn check_send_end_order(
    order: SendEndOrder,
    sender_link: RaceSessionSocket<'_>,
    recipient_link: RaceSessionSocket<'_>,
    organization: &OrganizationId,
    now: Timestamp,
    read: impl AsyncFn(Statement) -> std::result::Result<ReadOutcome, StoreFailure>,
    mut fence: impl AsyncFnMut(RaceFence) -> Result<()>,
) -> Result<()> {
    let RaceSessionSocket {
        socket: sender_socket,
        address: sender_address,
    } = sender_link;
    let RaceSessionSocket {
        socket: recipient_socket,
        address: recipient_address,
    } = recipient_link;
    let sender = bind(
        sender_socket,
        organization,
        &sender_address.machine_id,
        sender_address.session_id.as_str(),
    )
    .await?;
    let recipient = bind(
        recipient_socket,
        organization,
        &recipient_address.machine_id,
        recipient_address.session_id.as_str(),
    )
    .await?;
    let key = match order {
        SendEndOrder::SendFirst => 0xe971,
        SendEndOrder::EndFirst => 0xe972,
    };
    let request = send_request(key, &recipient.0, now)?;
    let message_rows = || Statement {
        sql: "SELECT message_id FROM mail_messages WHERE sender_request_id=?",
        args: vec![SqlValue::Text(request.request_id.to_string())],
    };
    let retained = || Statement {
        sql: "SELECT caller FROM runtime_request_log WHERE request_id=?",
        args: vec![SqlValue::Text(request.request_id.to_string())],
    };
    fence(RaceFence::Arm).await?;
    match order {
        SendEndOrder::SendFirst => {
            let (_, message) =
                tokio::try_join!(end(recipient_socket, organization, &recipient.1), async {
                    fence(RaceFence::Wait).await?;
                    let sent =
                        write(sender_socket, key, &sender.0, Some(&sender.1), &request).await?;
                    let CentralMailResult::Done(CentralMailAnswer::Queued { message_id }) = sent
                    else {
                        return Err(
                            format!("send before the held End was refused: {sent:?}").into()
                        );
                    };
                    assert_eq!(
                        read(message_rows()).await?.rows,
                        vec![vec![SqlValue::Text(message_id.to_string())]]
                    );
                    fence(RaceFence::Release).await?;
                    Ok(message_id)
                },)?;
            assert_eq!(
                read(message_rows()).await?.rows,
                vec![vec![SqlValue::Text(message.to_string())]]
            );
            assert_eq!(
                read(retained()).await?.rows,
                vec![vec![SqlValue::Text(
                    sender.1.central_session_id.to_string()
                )]]
            );
        }
        SendEndOrder::EndFirst => {
            let (sent, _) = tokio::try_join!(
                write(sender_socket, key, &sender.0, Some(&sender.1), &request),
                async {
                    fence(RaceFence::Wait).await?;
                    end(recipient_socket, organization, &recipient.1).await?;
                    assert!(read(message_rows()).await?.rows.is_empty());
                    fence(RaceFence::Release).await
                },
            )?;
            assert_eq!(
                sent,
                CentralMailResult::Refused(CentralMailRefusal::RecipientSessionEnded {
                    target: recipient.0
                })
            );
            assert!(read(message_rows()).await?.rows.is_empty());
            assert!(read(retained()).await?.rows.is_empty());
        }
    }
    Ok(())
}
