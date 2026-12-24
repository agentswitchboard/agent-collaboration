//! Dispatch already decoded machine events on their owning socket.
use super::super::workspace_machine_link_io::renew;
use super::{
    CentralObject, IncomingRequests, MachineRequestResult, OrgRuntime, close_enrollment_sockets,
    send,
};
use central_link_protocol::{DataFrame, ReceiptResult, ReplyPayload, RequestStatusAnswer};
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
                        correlation_id,
                        request,
                    )
                    .await
                } else {
                    self.dispatch_typed_machine_call(
                        runtime,
                        &socket,
                        &attachment,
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
                let settled = match runtime.apply_delivery_receipts(&attachment, requests).await {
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
                )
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
                )
            }
            IncomingRequests::Renewal {
                correlation_id,
                token,
            } => {
                let (result, termination) =
                    renew(&socket, runtime.as_ref(), &attachment, token.expose()).await?;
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
                    )
                };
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
                reply
            }
            IncomingRequests::Single(request) => {
                match self
                    .dispatch_machine_request(runtime.as_ref(), &attachment, &request)
                    .await?
                {
                    MachineRequestResult::Reply(reply) => {
                        self.send_reply_and_close_if_lapsed(&socket, &request, *reply, None)
                    }
                    // The request is answered before the close, as on the native host.
                    MachineRequestResult::AuthorityRefused(cause) => {
                        let reply = ReplyPayload::authority_refused(request.payload(), cause);
                        self.send_reply_and_close_if_lapsed(&socket, &request, reply, Some(cause))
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
                    let reply = match self
                        .dispatch_machine_request(runtime.as_ref(), &attachment, request)
                        .await?
                    {
                        MachineRequestResult::Reply(reply) => *reply,
                        MachineRequestResult::AuthorityRefused(cause) => {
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
                    self.send_reply_and_close_if_lapsed(
                        &socket,
                        request,
                        reply,
                        close_after_reply,
                    )?;
                }
                Ok(())
            }
        }
    }
}
