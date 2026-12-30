//! Link, mailbox and workspace fixture operations on the live object.
use super::super::OrgRuntime;
use super::{CentralObject, OrganizationId, error, statement_store};
use serde::Deserialize;
use worker::{Request, Response, Result};

pub(super) async fn control(
    object: &CentralObject,
    organization: OrganizationId,
    runtime: &std::sync::Arc<OrgRuntime>,
    mut request: Request,
) -> Result<Response> {
    let path = request.path();
    match path.as_str() {
        "/test/legacy-person-ticket-feed" => {
            use super::super::workspace_person_socket::{
                is_person_socket, mark_legacy_person_feed,
            };
            for socket in object
                .state
                .get_websockets()
                .into_iter()
                .filter(super::super::workspace_socket_attachment::socket_open)
            {
                if is_person_socket(&object.state, &socket)? {
                    mark_legacy_person_feed(&socket)?;
                    return Response::from_json(&true);
                }
            }
            Response::from_json(&false)
        }
        "/test/approval-claim-phase" => {
            use super::super::workspace_socket_attachment::{SocketAttachment, socket_open};
            let (item, settled): (central_link_protocol::MacCallDeliveryKey, bool) =
                request.json().await?;
            for socket in object
                .state
                .get_websockets()
                .into_iter()
                .filter(socket_open)
            {
                if super::super::workspace_person_socket::is_person_socket(&object.state, &socket)?
                {
                    continue;
                }
                if let Some(mut record) = SocketAttachment::read(&socket)? {
                    record.mac_calls.reopen_missed();
                    record.mac_calls.begin(item.clone()).map_err(|skip| {
                        error(format!("could not persist InFlight claim: {skip:?}"))
                    })?;
                    if settled {
                        let _ = record.mac_calls.reclaim_settled(&item);
                    }
                    record.save(&socket)?;
                    return Response::from_json(&true);
                }
            }
            Response::from_json(&false)
        }
        "/test/legacy-ticket-feed" | "/test/future-ticket-feed" | "/test/full-ticket-feed" => {
            use super::super::workspace_socket_attachment::{SocketAttachment, socket_open};
            for socket in object
                .state
                .get_websockets()
                .into_iter()
                .filter(socket_open)
            {
                if super::super::workspace_person_socket::is_person_socket(&object.state, &socket)?
                {
                    continue;
                }
                if let Some(mut record) = SocketAttachment::read(&socket)? {
                    if path == "/test/full-ticket-feed" {
                        let Some(first) = record.ticket_feeds.first().cloned() else {
                            continue;
                        };
                        let (calls, mail, run, ids): (
                            central_link_protocol::SocketMacCallState,
                            central_link_protocol::SocketDirectMailOffers,
                            workspace_ids::RouterRunId,
                            Vec<workspace_ids::TicketAuthoritySyncId>,
                        ) = request.json().await?;
                        record.mac_calls = calls;
                        record.mail_offers = mail;
                        record.registered_run = Some(run);
                        record.ticket_feeds = ids
                            .into_iter()
                            .map(|sync_id| {
                                let mut cursor = first.clone();
                                cursor.sync_id = sync_id;
                                cursor.cursor = 9_007_199_254_740_991;
                                cursor.stream_seq = cursor.cursor;
                                cursor
                            })
                            .collect();
                        let expected = serde_json::to_vec(&record).map_err(error)?;
                        let outcome = match record.save(&socket) {
                            Err(reason) => Err(reason.to_string()),
                            Ok(()) => {
                                let saved = SocketAttachment::read(&socket)?
                                    .ok_or_else(|| error("missing attachment"))?;
                                if serde_json::to_vec(&saved).map_err(error)? == expected {
                                    Ok(())
                                } else {
                                    Err("full attachment changed on read".to_owned())
                                }
                            }
                        };
                        return Response::from_json(&outcome);
                    }
                    if path == "/test/legacy-ticket-feed" {
                        record.ticket_feed_open = true;
                        record.ticket_feeds.clear();
                    } else if let Some(cursor) = record.ticket_feeds.first_mut() {
                        cursor.cursor = 9_007_199_254_740_991;
                    } else {
                        continue;
                    }
                    record.save(&socket)?;
                    return Response::from_json(&true);
                }
            }
            Response::from_json(&false)
        }
        "/test/s4a-wake-command" => {
            let command: workspace_model::s4a_wake_wire::WakeCommand = request.json().await?;
            Response::from_json(&runtime.execute_s4a_wake_command(command).await)
        }
        "/test/workspace-collaboration-command" => {
            let command: workspace_model::workspace_collaboration_wire::WorkspaceCollaborationCommand =
                request.json().await?;
            Response::from_json(&runtime.execute_workspace_collaboration(command).await)
        }
        "/test/workspace-bot-command" => {
            let command: workspace_model::workspace_bot_wire::WorkspaceBotCommand =
                request.json().await?;
            Response::from_json(&runtime.execute_workspace_bot(command).await)
        }
        "/test/list-sessions" => {
            use fleet_runtime_ports::Clock as _;
            struct ListSessionsTxError(central_storage::StoreFailure);
            impl From<sqlx_core::Error> for ListSessionsTxError {
                fn from(_: sqlx_core::Error) -> Self {
                    Self(central_storage::StoreFailure::Unavailable)
                }
            }
            let now_ms = object.clock.now().unix_millis();
            let org = organization.clone();
            let result: std::result::Result<
                Vec<workspace_ids::CentralSessionId>,
                central_storage::StoreFailure,
            > = object
                .connection
                .transaction(move |transaction| async move {
                    let mut loan = central_link_call_composition::OrganizationLoan::verify(
                        statement_store::WorkerExecutorLender::from_storage_executor(&transaction),
                        &org,
                    )
                    .await
                    .map_err(|_| ListSessionsTxError(central_storage::StoreFailure::Unavailable))?;
                    central_link_call_composition::list_organization_sessions_for_test(
                        &mut loan, &org, now_ms,
                    )
                    .await
                    .map_err(ListSessionsTxError)
                })
                .await
                .map_err(|error| error.0);
            Response::from_json(&result)
        }
        "/test/workspace-bot-direct-send" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase", deny_unknown_fields)]
            struct BotDirectSendCall {
                bot_id: workspace_ids::WorkspaceBotId,
                request: workspace_model::central_mail::CentralMailRequest,
            }
            let call: BotDirectSendCall = request.json().await?;
            Response::from_json(
                &runtime
                    .send_direct_message_from_workspace_bot(&call.bot_id, call.request)
                    .await,
            )
        }
        "/test/workspace-bot-boundary" => {
            #[derive(Deserialize)]
            #[serde(
                tag = "kind",
                rename_all = "camelCase",
                rename_all_fields = "camelCase",
                deny_unknown_fields
            )]
            enum BotBoundaryProbe {
                WorkspaceAccess {
                    bot_id: workspace_ids::WorkspaceBotId,
                    target_workspace_id: workspace_ids::WorkspaceId,
                },
                DirectSendToSession {
                    bot_id: workspace_ids::WorkspaceBotId,
                    recipient: workspace_ids::SessionRef,
                },
                NoticeFanout {
                    source_workspace_id: workspace_ids::WorkspaceId,
                    bot_id: workspace_ids::WorkspaceBotId,
                    thread_id: Option<workspace_ids::ThreadId>,
                    item: workspace_model::ItemRef,
                },
                MailDelivery {
                    origin_workspace_id: workspace_ids::WorkspaceId,
                    bot_id: workspace_ids::WorkspaceBotId,
                    item: Option<workspace_model::ItemRef>,
                    thread_id: Option<workspace_ids::ThreadId>,
                },
            }
            let probe: BotBoundaryProbe = request.json().await?;
            let result = match probe {
                BotBoundaryProbe::WorkspaceAccess {
                    bot_id,
                    target_workspace_id,
                } => {
                    runtime
                        .admit_workspace_bot_workspace_access(&bot_id, &target_workspace_id)
                        .await
                }
                BotBoundaryProbe::DirectSendToSession { bot_id, recipient } => {
                    runtime
                        .admit_workspace_bot_direct_send_to_session(&bot_id, &recipient)
                        .await
                }
                BotBoundaryProbe::NoticeFanout {
                    source_workspace_id,
                    bot_id,
                    thread_id,
                    item,
                } => {
                    runtime
                        .admit_workspace_bot_notice_fanout(
                            &source_workspace_id,
                            &bot_id,
                            thread_id.as_ref(),
                            &item,
                        )
                        .await
                }
                BotBoundaryProbe::MailDelivery {
                    origin_workspace_id,
                    bot_id,
                    item,
                    thread_id,
                } => {
                    runtime
                        .admit_workspace_bot_mail_delivery(
                            &origin_workspace_id,
                            &bot_id,
                            item.as_ref().map(|item| (item, thread_id.as_ref())),
                        )
                        .await
                }
            };
            Response::from_json(&result)
        }
        "/test/park-mail-pump" => {
            object
                .mail_offers
                .park_pump
                .store(request.json().await?, std::sync::atomic::Ordering::Relaxed);
            Response::from_json(&true)
        }
        "/test/pending-mail-drains" => {
            let machine: String = request.json().await?;
            let socket = object
                .state
                .get_websockets_with_tag(&machine)
                .into_iter()
                .find(super::super::workspace_socket_attachment::socket_open)
                .ok_or_else(|| error("machine socket missing"))?;
            let attachment =
                super::super::workspace_socket_attachment::SocketAttachment::read(&socket)?
                    .ok_or_else(|| error("missing attachment"))?;
            Response::from_json(&attachment.pending_mail_drains)
        }
        "/test/first-mail-scan" => {
            let token: String = request.json().await?;
            let connection = runtime
                .admit_machine_connection(&token)
                .await
                .map_err(error)?
                .map_err(|_| error("refused"))?;
            let fleet_contracts::mail_link::WelcomeScanOutcome::Ready(page) = runtime
                .windowed_welcome_scan_page_in_held_turn(
                    connection.attachment_ref(),
                    None,
                    None,
                    false,
                )
                .await
                .map_err(error)?
            else {
                return Err(error("lapsed"));
            };
            Response::from_json(&(
                page.deliveries.len(),
                page.exhausted,
                page.next_cursor.map(|key| key.message_id),
            ))
        }
        "/test/mail-admission-failure" => {
            let (targets, remote, remaining) = request.json().await?;
            runtime.fail_mail_admissions(targets, remote, remaining);
            Response::from_json(&true)
        }
        "/test/mail-admission-count" => Response::from_json(&runtime.mail_admission_count()),
        "/test/windowed-welcome-ids" => {
            let token: String = request.json().await?;
            let result: std::result::Result<
                Option<Vec<workspace_ids::MessageId>>,
                central_storage::StoreFailure,
            > = match runtime.admit_machine_connection(&token).await {
                Err(failure) => Err(failure),
                Ok(Err(_)) => Ok(None),
                Ok(Ok(connection)) => {
                    let attachment = connection.attachment();
                    let mut cursor = None;
                    let mut all_ids = Vec::new();
                    let mut failed = None;
                    let mut lapsed = false;
                    loop {
                        match runtime
                            .windowed_welcome_scan_page_in_held_turn(
                                &attachment,
                                cursor.as_ref(),
                                None,
                                false,
                            )
                            .await
                        {
                            Err(failure) => {
                                failed = Some(failure);
                                break;
                            }
                            Ok(
                                fleet_contracts::mail_link::WelcomeScanOutcome::AuthorityLapsed(_),
                            ) => {
                                lapsed = true;
                                break;
                            }
                            Ok(fleet_contracts::mail_link::WelcomeScanOutcome::Ready(rows)) => {
                                cursor = rows.next_cursor;
                                all_ids.extend(
                                    rows.deliveries
                                        .into_iter()
                                        .map(|row| row.message.message_id),
                                );
                                if rows.exhausted {
                                    break;
                                }
                            }
                        }
                    }
                    if let Some(failure) = failed {
                        Err(failure)
                    } else if lapsed {
                        Ok(None)
                    } else {
                        Ok(Some(all_ids))
                    }
                }
            };
            Response::from_json(&result)
        }
        "/test/prepare-windowed-delivery" => {
            let (token, message_id): (String, workspace_ids::MessageId) = request.json().await?;
            let result: std::result::Result<&'static str, central_storage::StoreFailure> =
                match runtime.admit_machine_connection(&token).await {
                    Err(failure) => Err(failure),
                    Ok(Err(_)) => Ok("authorityLapsed"),
                    Ok(Ok(connection)) => match runtime
                        .prepare_windowed_delivery(&connection.attachment(), &message_id)
                        .await
                    {
                        Err(failure) => Err(failure),
                        Ok(fleet_contracts::mail_link::WindowedDeliveryDecision::Ready(_)) => {
                            Ok("ready")
                        }
                        Ok(fleet_contracts::mail_link::WindowedDeliveryDecision::RemoteWorkspaceUnavailable)=>Ok("remoteWorkspaceUnavailable"),
                        Ok(fleet_contracts::mail_link::WindowedDeliveryDecision::Ineligible) => {
                            Ok("ineligible")
                        }
                        Ok(
                            fleet_contracts::mail_link::WindowedDeliveryDecision::AuthorityLapsed(
                                _,
                            ),
                        ) => Ok("authorityLapsed"),
                    },
                };
            Response::from_json(&result)
        }
        "/test/direct-receipt-fixture" => {
            let (authority, message, receipt): (
                fleet_contracts::MachineConnectionAttachment,
                workspace_ids::MessageId,
                workspace_model::central_mail::ReceiptKind,
            ) = request.json().await?;
            use collaboration_central_core::{MailReceiptBatchSettlement, MailReceiptItemOutcome};
            use fleet_contracts::mail_link::MailReceiptSettlement;
            let frame = [central_link_protocol::Receipt {
                message_id: message,
                kind: receipt,
                target_generation: Some(central_link_protocol::AttachmentGeneration::INITIAL),
            }];
            let result = runtime
                .apply_delivery_receipts(&authority, &frame)
                .await
                .answer
                .and_then(|settlement| {
                    Ok(match settlement {
                        MailReceiptBatchSettlement::AuthorityLapsed(cause) => {
                            MailReceiptSettlement::AuthorityLapsed(cause)
                        }
                        MailReceiptBatchSettlement::Settled(mut items) => match items
                            .pop()
                            .ok_or(central_storage::StoreFailure::Unavailable)?
                            .outcome
                        {
                            MailReceiptItemOutcome::Applied => MailReceiptSettlement::Applied,
                            MailReceiptItemOutcome::Stop(result) => {
                                MailReceiptSettlement::Stop(result)
                            }
                        },
                    })
                });
            Response::from_json(&result)
        }
        "/test/lease-cost" => {
            let arm = request.json::<bool>().await?;
            let mut cost = object
                .controls
                .lease_cost
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            Response::from_json(&std::mem::replace(&mut *cost, arm.then_some([0, 0])))
        }
        "/test/workspace-page-read-observations" => {
            let arm = request.json::<bool>().await?;
            let mut observations = object
                .controls
                .workspace_page_reads
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let observed = observations.take();
            if arm {
                *observations = Some(Vec::new());
            }
            Response::from_json(&observed)
        }
        "/test/retired-page-read-observations" => {
            let arm = request.json::<bool>().await?;
            let mut observations = object
                .controls
                .retired_page_reads
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            Response::from_json(&std::mem::replace(&mut *observations, arm.then(Vec::new)))
        }
        "/test/direct-mark-guard-read-observations" => {
            let arm = request.json::<bool>().await?;
            let mut observations = object
                .controls
                .direct_mark_guard_reads
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            Response::from_json(&std::mem::replace(&mut *observations, arm.then(Vec::new)))
        }
        "/test/completion-attempts" => {
            Response::from_json(&runtime.runtime().completion_attempts())
        }
        "/test/receipt-counts" => Response::from_json(&(
            object.clock.receipt_enrollment_reads(),
            runtime.after_event_count(),
            object
                .mail_offers
                .attachment_save_count
                .load(std::sync::atomic::Ordering::Relaxed),
        )),
        "/test/fail-receipt-batch" => {
            object.clock.fail_next_receipt_batch();
            Response::from_json(&true)
        }
        "/test/receipt-claim" => {
            let id: Option<workspace_ids::MessageId> = request.json().await?;
            if let Some(id) = id {
                runtime.arm_receipt_claim(id);
            }
            Response::from_json(&runtime.receipt_claim_retained())
        }
        "/test/lose-receipt-answer" => {
            runtime.lose_next_receipt_answer();
            Response::from_json(&true)
        }
        _ => Response::error("unknown workspace control", 404),
    }
}
