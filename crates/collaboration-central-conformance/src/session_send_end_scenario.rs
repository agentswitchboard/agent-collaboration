//! Force both Send/End orders on the enrolled links and inspect the owning store.
use central_link_protocol::SessionRequestProof;
use central_storage::{ReadOutcome, SqlValue, Statement, StoreFailure};
use fleet_identity_protocol::OrganizationId;
use reqwest_websocket::WebSocket;
use workspace_ids::{RequestId, SessionRef};
use workspace_model::{
    RefusalReason, Timestamp,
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

#[derive(Clone, Copy)]
pub enum EndingSession {
    Sender,
    Recipient,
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
    (order, ending): (SendEndOrder, EndingSession),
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
    if matches!(ending, EndingSession::Sender) {
        return check_sender_end_order(
            order,
            sender_socket,
            organization,
            &sender,
            (&recipient.0, now),
            read,
            fence,
        )
        .await;
    }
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
                    target: recipient.0.clone(),
                })
            );
            assert!(read(message_rows()).await?.rows.is_empty());
            assert!(read(retained()).await?.rows.is_empty());
        }
    }
    Ok(())
}

async fn check_sender_end_order(
    order: SendEndOrder,
    socket: &mut WebSocket,
    organization: &OrganizationId,
    (sender, proof): &(SessionRef, SessionRequestProof),
    (recipient, now): (&SessionRef, Timestamp),
    read: impl AsyncFn(Statement) -> std::result::Result<ReadOutcome, StoreFailure>,
    mut fence: impl AsyncFnMut(RaceFence) -> Result<()>,
) -> Result<()> {
    let accepted_request = send_request(0xe973, recipient, now)?;
    let accepted = write(socket, 0xe973, sender, Some(proof), &accepted_request).await?;
    let CentralMailResult::Done(CentralMailAnswer::Queued { message_id }) = &accepted else {
        return Err("the sender must accept a request before it ends".into());
    };
    let accepted_rows = vec![vec![
        SqlValue::Text(message_id.to_string()),
        SqlValue::Text(proof.central_session_id.to_string()),
    ]];
    let refused =
        CentralMailResult::Refused(CentralMailRefusal::Workspace(RefusalReason::SessionEnded));
    let state = || Statement {
        sql: "SELECT session_state FROM actor_machine_sessions WHERE central_session_id=?",
        args: vec![SqlValue::Text(proof.central_session_id.to_string())],
    };
    let new_request = send_request(0xe974, recipient, now)?;
    match order {
        SendEndOrder::SendFirst => {
            let fresh = write(socket, 0xe974, sender, Some(proof), &new_request).await?;
            let CentralMailResult::Done(CentralMailAnswer::Queued { message_id }) = fresh else {
                return Err("the fresh Send should commit before the sender's End".into());
            };
            assert_eq!(
                write(socket, 0xe975, sender, Some(proof), &accepted_request).await?,
                accepted
            );
            let fresh_rows = vec![vec![
                SqlValue::Text(message_id.to_string()),
                SqlValue::Text(proof.central_session_id.to_string()),
            ]];
            fence(RaceFence::Arm).await?;
            tokio::try_join!(end(socket, organization, proof), async {
                fence(RaceFence::Wait).await?;
                assert_eq!(
                    read(state()).await?.rows,
                    vec![vec![SqlValue::Text("active".into())]]
                );
                assert_eq!(
                    read(send_effect(&new_request.request_id)).await?.rows,
                    fresh_rows
                );
                fence(RaceFence::Release).await
            })?;
            assert_eq!(
                read(send_effect(&new_request.request_id)).await?.rows,
                fresh_rows
            );
        }
        SendEndOrder::EndFirst => {
            end(socket, organization, proof).await?;
            fence(RaceFence::Arm).await?;
            let (result, _) = tokio::try_join!(
                write(socket, 0xe974, sender, Some(proof), &new_request),
                async {
                    fence(RaceFence::Wait).await?;
                    assert_eq!(
                        read(state()).await?.rows,
                        vec![vec![SqlValue::Text("ended".into())]]
                    );
                    assert!(
                        read(send_effect(&new_request.request_id))
                            .await?
                            .rows
                            .is_empty()
                    );
                    fence(RaceFence::Release).await
                }
            )?;
            assert_eq!(result, refused);
            assert!(
                read(send_effect(&new_request.request_id))
                    .await?
                    .rows
                    .is_empty()
            );
        }
    }
    assert_eq!(
        write(socket, 0xe976, sender, Some(proof), &accepted_request).await?,
        refused
    );
    assert_eq!(
        read(send_effect(&accepted_request.request_id)).await?.rows,
        accepted_rows
    );
    let after_end = send_request(0xe977, recipient, now)?;
    assert_eq!(
        write(socket, 0xe977, sender, Some(proof), &after_end).await?,
        refused
    );
    assert!(
        read(send_effect(&after_end.request_id))
            .await?
            .rows
            .is_empty()
    );
    Ok(())
}

fn send_effect(request: &RequestId) -> Statement {
    Statement {
        sql: "SELECT message_id, (SELECT caller FROM runtime_request_log WHERE request_id=?1) FROM mail_messages WHERE sender_request_id=?1 UNION ALL SELECT NULL,caller FROM runtime_request_log WHERE request_id=?1 AND NOT EXISTS(SELECT 1 FROM mail_messages WHERE sender_request_id=?1)",
        args: vec![SqlValue::Text(request.to_string())],
    }
}

/// Races a real Send frame against the host's authenticated Central-side End entry.
pub async fn check_sender_end_through_owner(
    (order, now): (SendEndOrder, Timestamp),
    sender_link: RaceSessionSocket<'_>,
    recipient_link: RaceSessionSocket<'_>,
    organization: &OrganizationId,
    read: impl AsyncFn(Statement) -> std::result::Result<ReadOutcome, StoreFailure>,
    mut fence: impl AsyncFnMut(RaceFence) -> Result<()>,
    apply_end: impl AsyncFnOnce(&SessionRequestProof) -> Result<()>,
) -> Result<()> {
    let (sender, proof) = bind(
        sender_link.socket,
        organization,
        &sender_link.address.machine_id,
        sender_link.address.session_id.as_str(),
    )
    .await?;
    let (recipient, _) = bind(
        recipient_link.socket,
        organization,
        &recipient_link.address.machine_id,
        recipient_link.address.session_id.as_str(),
    )
    .await?;
    let socket = sender_link.socket;
    let before = send_request(0xe978, &recipient, now)?;
    let accepted = write(socket, 0xe978, &sender, Some(&proof), &before).await?;
    let CentralMailResult::Done(CentralMailAnswer::Queued { message_id }) = accepted else {
        return Err("the sender must own a retained answer before its End".into());
    };
    let before_rows = vec![vec![
        SqlValue::Text(message_id.to_string()),
        SqlValue::Text(proof.central_session_id.to_string()),
    ]];
    let racing = send_request(0xe979, &recipient, now)?;
    let refused =
        CentralMailResult::Refused(CentralMailRefusal::Workspace(RefusalReason::SessionEnded));
    fence(RaceFence::Arm).await?;
    match order {
        SendEndOrder::SendFirst => {
            let (_, created) = tokio::try_join!(apply_end(&proof), async {
                fence(RaceFence::Wait).await?;
                let sent = write(socket, 0xe979, &sender, Some(&proof), &racing).await?;
                let CentralMailResult::Done(CentralMailAnswer::Queued { message_id }) = sent else {
                    return Err("Send refused while the Central-side End was held".into());
                };
                let created = vec![vec![
                    SqlValue::Text(message_id.to_string()),
                    SqlValue::Text(proof.central_session_id.to_string()),
                ]];
                assert_eq!(read(send_effect(&racing.request_id)).await?.rows, created);
                fence(RaceFence::Release).await?;
                Ok(created)
            })?;
            assert_eq!(read(send_effect(&racing.request_id)).await?.rows, created);
        }
        SendEndOrder::EndFirst => {
            let (sent, _) = tokio::try_join!(
                write(socket, 0xe979, &sender, Some(&proof), &racing),
                async {
                    fence(RaceFence::Wait).await?;
                    apply_end(&proof).await?;
                    assert!(read(send_effect(&racing.request_id)).await?.rows.is_empty());
                    fence(RaceFence::Release).await
                }
            )?;
            assert_eq!(sent, refused);
            assert!(read(send_effect(&racing.request_id)).await?.rows.is_empty());
        }
    }
    assert_eq!(
        write(socket, 0xe97a, &sender, Some(&proof), &before).await?,
        refused
    );
    assert_eq!(
        read(send_effect(&before.request_id)).await?.rows,
        before_rows
    );
    Ok(())
}
