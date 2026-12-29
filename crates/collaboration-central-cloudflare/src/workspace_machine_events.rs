//! Dispatch already decoded machine events on their owning socket.
use super::super::workspace_machine_link_io::renew;
use super::{
    CentralObject, IncomingRequests, MachineRequestResult, OrgRuntime, close_enrollment_sockets,
    send,
};
use central_link_protocol::{
    DataFrame, EgressReader, MacVocabulary, ReceiptResult, ReplyPayload, RequestStatusAnswer,
};
use collaboration_central_core::{
    MachineLinkRequestAuthority, MailReceiptBatchSettlement, RenewalTermination,
};
use fleet_contracts::MachineConnectionAttachment;
use worker::{Result, WebSocket};

impl CentralObject {
    pub(super) async fn dispatch_machine_event(
        &self,
        runtime: &std::sync::Arc<OrgRuntime>,
        socket: WebSocket,
        attachment: MachineConnectionAttachment,
        vocabulary: MacVocabulary,
        requests: IncomingRequests,
    ) -> Result<()> {
        match requests {
            IncomingRequests::MacReply {
                correlation_id,
                result,
            } => {
                self.admit_mac_reply(runtime, &socket, correlation_id, *result)
                    .await
            }
            IncomingRequests::Capabilities(announcement) => {
                self.announce_mac_capabilities(runtime, &socket, &attachment, announcement)
                    .await
            }
            #[cfg(feature = "test-support")]
            IncomingRequests::FixtureProbe {
                correlation_id,
                request,
            } => {
                if runtime.fixture_link_calls_enabled() {
                    self.dispatch_fixture_probe(
                        runtime,
                        &socket,
                        &attachment,
                        vocabulary,
                        correlation_id,
                        request,
                    )
                    .await
                } else {
                    self.dispatch_typed_machine_call(
                        runtime,
                        &socket,
                        &attachment,
                        vocabulary,
                        correlation_id,
                        None,
                    )
                    .await
                }
            }
            IncomingRequests::Typed {
                correlation_id,
                request,
            } => {
                self.dispatch_typed_machine_call(
                    runtime,
                    &socket,
                    &attachment,
                    vocabulary,
                    correlation_id,
                    request.map(|call| *call),
                )
                .await
            }
            IncomingRequests::Receipts {
                correlation_id,
                receipts,
            } => {
                let requests = receipts.receipts();
                let response = runtime.apply_delivery_receipts(&attachment, requests).await;
                let settled = match response.answer {
                    Ok(MailReceiptBatchSettlement::Settled(items)) => items,
                    Ok(MailReceiptBatchSettlement::AuthorityLapsed(cause)) => {
                        return self.close_machine_authority(&socket, cause);
                    }
                    Err(_) => {
                        return self.close_machine_link(&socket, 1011, Some("central unavailable"));
                    }
                };
                let mut results = Vec::with_capacity(requests.len());
                let mut releases = Vec::new();
                for (receipt, item) in requests.iter().zip(settled) {
                    let result = item.outcome.result();
                    if result != ReceiptResult::NotApplicable {
                        releases.push((item.message_id, receipt.target_generation));
                    }
                    results.push(result);
                }
                self.release_mail_receipts_batch(
                    runtime,
                    &socket,
                    &releases,
                    #[cfg(feature = "test-support")]
                    requests,
                )
                .await?;
                send(
                    &socket,
                    DataFrame::ReceiptResults {
                        correlation_id,
                        results,
                    },
                    EgressReader::Mac(vocabulary),
                )?;
                self.after_write(runtime, response.after_reply);
                Ok(())
            }
            IncomingRequests::Status {
                correlation_id,
                caller,
                query,
                session_proof,
            } => {
                let result = match runtime.restore_machine_link_request(&attachment).await {
                    Ok(MachineLinkRequestAuthority::Admitted(active)) => {
                        runtime
                            .status_for_link_caller(active, caller, &query, session_proof)
                            .await
                    }
                    Ok(MachineLinkRequestAuthority::Refused(cause)) => {
                        return self.close_machine_authority(&socket, cause);
                    }
                    Ok(MachineLinkRequestAuthority::TemporarilyUnavailable) => {
                        Ok(RequestStatusAnswer::CentralUnavailable {})
                    }
                    Err(failure) => Err(failure),
                };
                let Ok(result) = result else {
                    return self.close_machine_link(&socket, 1011, Some("central unavailable"));
                };
                send(
                    &socket,
                    DataFrame::RequestStatusReply {
                        correlation_id,
                        result: Box::new(result),
                    },
                    EgressReader::Mac(vocabulary),
                )
            }
            IncomingRequests::Renewal {
                correlation_id,
                token,
            } => {
                let reply_turns = fleet_runtime::ReplyTurns::default();
                let (result, termination, renewed) = renew(
                    &socket,
                    runtime.as_ref(),
                    &attachment,
                    token.expose(),
                    &reply_turns,
                )
                .await?;
                #[cfg(feature = "test-support")]
                let fail_send = matches!(termination, Some(RenewalTermination::EndEnrollment(_)))
                    && runtime.take_idle_renewal_send_failure();
                #[cfg(not(feature = "test-support"))]
                let fail_send = false;
                let reply = if fail_send {
                    Err(worker::Error::RustError(
                        "fixture idle renewal send failed".into(),
                    ))
                } else {
                    send(
                        &socket,
                        DataFrame::MachineTokenRenewal {
                            correlation_id,
                            result,
                        },
                        EgressReader::Mac(vocabulary),
                    )
                };
                // Release deferred units before recovery can wait for a live offer.
                drop(reply_turns);
                #[cfg(feature = "test-support")]
                if !fail_send
                    && reply.is_err()
                    && matches!(termination, Some(RenewalTermination::EndEnrollment(_)))
                {
                    runtime
                        .runtime()
                        .pause_points()
                        .reached_central(
                            fleet_runtime::PausePoint::AfterIdleRenewalPlatformSendError,
                        )
                        .await;
                }
                if let Some(termination) = termination {
                    let closed = self.close_machine_authority(&socket, termination.cause());
                    if let RenewalTermination::EndEnrollment(ended) = termination {
                        #[cfg(feature = "test-support")]
                        runtime
                            .runtime()
                            .pause_points()
                            .reached_central(fleet_runtime::PausePoint::BeforeIdleEnrollmentCleanup)
                            .await;
                        close_enrollment_sockets(
                            &self.state,
                            &self.pending_mac_calls,
                            &ended,
                            Some(&socket),
                        );
                        #[cfg(feature = "test-support")]
                        runtime
                            .runtime()
                            .pause_points()
                            .reached_central(fleet_runtime::PausePoint::AfterIdleEnrollmentCleanup)
                            .await;
                    }
                    return reply.and(closed);
                }
                reply?;
                if let Some(renewed) = renewed {
                    self.recover_after_renewal(runtime, &socket, renewed)
                        .await?;
                }
                Ok(())
            }
            IncomingRequests::Single(request) => {
                match self
                    .dispatch_machine_request(runtime.as_ref(), &attachment, &request)
                    .await?
                {
                    MachineRequestResult::Reply(reply, after) => {
                        #[cfg(feature = "test-support")]
                        runtime
                            .runtime()
                            .pause_points()
                            .reached_central(fleet_runtime::PausePoint::BeforeLinkReplyWrite)
                            .await;
                        self.send_reply_and_close_if_lapsed(
                            &socket, vocabulary, &request, *reply, None,
                        )?;
                        self.after_write(runtime, after);
                        Ok(())
                    }
                    // The request is answered before the close, as on the native host.
                    MachineRequestResult::AuthorityRefused(cause, after) => {
                        let reply = ReplyPayload::authority_refused(request.payload(), cause);
                        self.send_reply_and_close_if_lapsed(
                            &socket,
                            vocabulary,
                            &request,
                            reply,
                            Some(cause),
                        )?;
                        self.after_write(runtime, after);
                        Ok(())
                    }
                    MachineRequestResult::Unavailable => self.close_machine_link(
                        &socket,
                        1008,
                        Some("machine admission unavailable"),
                    ),
                }
            }
            IncomingRequests::Batch(requests) => {
                let mut lapsed = None;
                let mut members = requests.requests().iter().peekable();
                while let Some(request) = members.next() {
                    // Every member restores live provenance and enters its own applying turn.
                    // Semantic refusals are replies, so they cannot skip later members.
                    let mut after = None;
                    let reply = match self
                        .dispatch_machine_request(runtime.as_ref(), &attachment, request)
                        .await?
                    {
                        MachineRequestResult::Reply(reply, work) => {
                            after = work;
                            *reply
                        }
                        MachineRequestResult::AuthorityRefused(cause, work) => {
                            after = work;
                            lapsed = lapsed.or(Some(cause));
                            ReplyPayload::authority_refused(request.payload(), cause)
                        }
                        MachineRequestResult::Unavailable => {
                            ReplyPayload::central_unavailable(request.payload())
                        }
                    };
                    // A lapsed authority closes the link with the last member's reply.
                    let close_after_reply = if members.peek().is_none() {
                        lapsed
                    } else {
                        None
                    };
                    #[cfg(feature = "test-support")]
                    runtime
                        .runtime()
                        .pause_points()
                        .reached_central(fleet_runtime::PausePoint::BeforeLinkReplyWrite)
                        .await;
                    self.send_reply_and_close_if_lapsed(
                        &socket,
                        vocabulary,
                        request,
                        reply,
                        close_after_reply,
                    )?;
                    self.after_write(runtime, after);
                }
                Ok(())
            }
        }
    }
    pub(super) async fn recover_after_renewal(
        &self,
        runtime: &OrgRuntime,
        socket: &WebSocket,
        machine: collaboration_central_core::ValidatedMachineConnection,
    ) -> Result<()> {
        use super::super::workspace_socket_attachment::{SocketAttachment, is_current_socket};
        use central_link_call_composition::approval_renewal::ApprovalRenewal;
        let Some(tag) = super::super::workspace_socket_attachment::socket_tag(&self.state, socket)
        else {
            return Ok(());
        };
        if let Some(recover) = runtime.recover_session_controls(machine.clone()) {
            self.pending_mac_calls
                .run_socket_completion(&self.state, socket, recover);
        }
        let rounds = self.pending_mac_calls.rounds_for(tag);
        let (wake, ready) = futures_channel::oneshot::channel();
        if rounds.defer_renewal(move || {
            let _ = wake.send(());
        }) && ready.await.is_err()
        {
            return Ok(());
        }
        let Some(initial) = SocketAttachment::read(socket)? else {
            return Ok(());
        };
        for item in initial.mac_calls.pending_approvals() {
            if rounds.is_active(&item) {
                continue;
            }
            let _turn = runtime.runtime().take_central_turn_for_admission().await;
            if !is_current_socket(&self.state, socket, machine.machine_id()) {
                return Ok(());
            }
            let owed = match self.claim_still_owed(runtime, &machine, &item).await {
                Ok(owed) => owed,
                Err(error) => {
                    worker::console_warn!("approval recovery could not reconcile claim: {error:?}");
                    continue;
                }
            };
            let Some(mut current) = SocketAttachment::read(socket)? else {
                return Ok(());
            };
            if current.authority != initial.authority || rounds.is_active(&item) {
                continue;
            }
            current.mac_calls.reconcile_abandoned(&item, owed);
            current.save(socket)?;
        }
        let Some(initial) = SocketAttachment::read(socket)? else {
            return Ok(());
        };
        let scan = ApprovalRenewal::for_socket(&initial.mac_calls, initial.registered_run);
        let owner = runtime.runtime();
        let Ok(page) = scan
            .read(
                owner.statement_host(),
                machine.attachment_ref(),
                owner.clock().now(),
            )
            .await
        else {
            worker::console_warn!("approval renewal read failed");
            return Ok(());
        };
        if !page || !is_current_socket(&self.state, socket, machine.machine_id()) {
            return Ok(());
        }
        let Some(mut current) = SocketAttachment::read(socket)? else {
            return Ok(());
        };
        if &current.authority != machine.attachment_ref() {
            return Ok(());
        }
        current.mac_calls.reopen_missed();
        let run = current.registered_run.clone().filter(|_| {
            current
                .mac_calls
                .handles(central_link_protocol::MacCallKind::DeliverEnding)
        });
        let notices = current
            .mac_calls
            .handles(central_link_protocol::MacCallKind::ApprovalNotice);
        current.save(socket)?;
        if let Some(recover) = runtime.recover_approval_round(machine, run, notices) {
            self.pending_mac_calls
                .run_socket_completion(&self.state, socket, recover);
        }
        Ok(())
    }
    async fn claim_still_owed(
        &self,
        runtime: &OrgRuntime,
        machine: &collaboration_central_core::ValidatedMachineConnection,
        item: &central_link_protocol::MacCallDeliveryKey,
    ) -> std::result::Result<bool, central_storage::StoreFailure> {
        use central_link_protocol::{
            MacCallDeliveryKey,
            approval_rpc::{ApprovalHolderTarget, ApprovalNotice, ApprovalNoticeTarget},
        };
        match item {
            MacCallDeliveryKey::Ending(id, run) => {
                runtime
                    .approval_ending_is_owed_in_held_turn(
                        &ApprovalHolderTarget {
                            organization_id: machine.organization_id().clone(),
                            machine_id: machine.machine_id().clone(),
                            enrollment_id: machine.enrollment_id().clone(),
                            router_run: run.clone(),
                        },
                        id,
                    )
                    .await
            }
            MacCallDeliveryKey::Notice(id, session) => runtime
                .approval_notice_deadline_in_held_turn(&fleet_rpc::Envelope {
                    target: ApprovalNoticeTarget {
                        organization_id: machine.organization_id().clone(),
                        machine_id: machine.machine_id().clone(),
                        enrollment_id: machine.enrollment_id().clone(),
                        session_id: session.clone(),
                    },
                    body: ApprovalNotice {
                        request_id: id.clone(),
                    },
                })
                .await
                .map(|deadline| {
                    deadline.is_some_and(|at| {
                        runtime.runtime().clock().now().unix_millis() < at.timestamp_millis()
                    })
                }),
            MacCallDeliveryKey::ScheduleRunStart(..) => {
                Err(central_storage::StoreFailure::Unavailable)
            }
        }
    }
}
