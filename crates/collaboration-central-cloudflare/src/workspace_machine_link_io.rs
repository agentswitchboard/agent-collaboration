//! Physical Workerd socket I/O shared by backlog and live delivery.

use super::workspace_link_text::write_central_text;
use super::workspace_pending_mac_calls::PendingMacCalls;
use central_link_protocol::{LinkSizeRefusal, LiveOfferOutcome};
use collaboration_central_core::{PreparedMailOffer, RenewalTermination, project_renewal_refusal};
use fleet_contracts::MachineConnectionAttachment;
use fleet_contracts::mail_link::REMOTE_WORKSPACE_RETRY_ATTEMPTS;
use std::sync::Arc;
use std::{
    collections::BTreeSet,
    sync::{Mutex, PoisonError},
};
use worker::{Result, WebSocket, WebSocketIncomingMessage};
use worker::{State, send::SendWrapper};
use workspace_ids::MessageId;

use super::{
    CentralObject, OrgRuntime,
    workspace_socket_attachment::{SocketAttachment, socket_open, socket_tag},
};

#[derive(Clone, Default)]
pub(super) struct WorkerMailOffers {
    #[cfg(feature = "test-support")]
    pub(super) attachment_save_count: Arc<std::sync::atomic::AtomicUsize>,
    #[cfg(feature = "test-support")]
    pub(super) park_pump: Arc<std::sync::atomic::AtomicBool>,
    awaiting_welcome: Arc<Mutex<BTreeSet<String>>>,
    active_welcome_pumps: Arc<Mutex<BTreeSet<String>>>,
}

impl WorkerMailOffers {
    pub(super) fn begin_welcome(&self, tag: String) {
        self.awaiting_welcome
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(tag);
    }

    pub(super) fn forget(&self, tag: &str) {
        self.awaiting_welcome
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(tag);
    }

    pub(super) fn begin_pump(&self, tag: String) -> Option<PumpGuard> {
        #[cfg(feature = "test-support")]
        if self.park_pump.load(std::sync::atomic::Ordering::Relaxed) {
            return None;
        }
        let active = self.active_welcome_pumps.clone();
        let acquired = active
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(tag.clone());
        if acquired {
            Some(PumpGuard { active, tag })
        } else {
            None
        }
    }

    fn can_offer(&self, tag: &str) -> bool {
        !self
            .awaiting_welcome
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(tag)
    }
}

impl CentralObject {
    pub(super) fn forget_mail_offers(&self, socket: &WebSocket) {
        if let Some(tag) = socket_tag(&self.state, socket) {
            self.mail_offers.forget(&tag);
        }
    }

    pub(super) fn machine_text(
        &self,
        socket: &WebSocket,
        incoming: WebSocketIncomingMessage,
    ) -> Result<Option<String>> {
        let WebSocketIncomingMessage::String(text) = incoming else {
            self.close_machine_link(socket, 1008, Some("text frame required"))?;
            return Ok(None);
        };
        if let Err(refusal) = LinkSizeRefusal::check_length(text.len()) {
            self.close_machine_link(socket, refusal.code(), Some(refusal.reason()))?;
            return Ok(None);
        }
        Ok(Some(text))
    }

    pub(super) fn close_machine_link(
        &self,
        socket: &WebSocket,
        code: u16,
        reason: Option<&str>,
    ) -> Result<()> {
        self.forget_mail_offers(socket);
        self.pending_mac_calls
            .close(&self.state, socket, code, reason)
    }

    pub(super) fn close_machine_authority(
        &self,
        socket: &WebSocket,
        cause: central_link_protocol::MachineLinkCloseCode,
    ) -> Result<()> {
        self.close_machine_link(socket, cause.code(), None)
    }
}

impl CentralObject {
    pub(super) fn welcome_pump(&self) -> WelcomeMailPump {
        WelcomeMailPump {
            state: self.state.clone(),
            pending_mac_calls: self.pending_mac_calls.clone(),
            mail_offers: self.mail_offers.clone(),
        }
    }

    pub(super) fn ready_mail(&self) -> ReadyMail {
        ReadyMail {
            pump: self.welcome_pump(),
            runtime: self.runtime.clone(),
            mail_pushes: self.mail_pushes.clone(),
            mail_backlogs: self.mail_backlogs.clone(),
            mail_retirements: self.mail_retirements.clone(),
        }
    }

    pub(super) async fn flush_ready_mail(&self, runtime: &OrgRuntime) {
        self.ready_mail().flush_ready_mail(runtime).await;
    }

    pub(super) async fn release_mail_receipts_batch(
        &self,
        runtime: &OrgRuntime,
        socket: &WebSocket,
        releases: &[(
            MessageId,
            Option<central_link_protocol::AttachmentGeneration>,
        )],
        #[cfg(feature = "test-support")] requests: &[central_link_protocol::Receipt],
    ) -> Result<()> {
        if releases.is_empty() {
            return Ok(());
        }
        let _turn = runtime.runtime().take_central_turn_for_admission().await;
        let Some(mut attachment) = SocketAttachment::read(socket)? else {
            return Ok(());
        };
        #[cfg(feature = "test-support")]
        runtime.seed_receipt_claim(&mut attachment.mail_offers, requests);
        let mut changed = false;
        for (id, generation) in releases {
            changed |= attachment
                .mail_offers
                .release_for_generation(id, *generation);
        }
        #[cfg(feature = "test-support")]
        runtime.observe_receipt_claim(&attachment.mail_offers);
        if changed {
            #[cfg(feature = "test-support")]
            self.mail_offers
                .attachment_save_count
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            attachment.save(socket)?;
        }
        Ok(())
    }

    pub(super) async fn resume_deferred_mail(
        &self,
        runtime: &OrgRuntime,
        socket: &WebSocket,
        retirement_observed: bool,
    ) -> Result<()> {
        self.ready_mail()
            .resume_deferred_mail(runtime, socket, retirement_observed)
            .await
    }
}

pub(super) struct ReadyMail {
    pump: WelcomeMailPump,
    runtime: Arc<futures_util::lock::Mutex<Option<Arc<OrgRuntime>>>>,
    mail_retirements: Arc<std::sync::Mutex<std::collections::BTreeSet<workspace_ids::MachineId>>>,
    mail_backlogs: Arc<
        std::sync::Mutex<
            std::collections::BTreeSet<collaboration_central_core::MovedSessionBacklog>,
        >,
    >,
    mail_pushes: Arc<std::sync::Mutex<Vec<fleet_contracts::MailDeliveryReady>>>,
}

impl ReadyMail {
    async fn arm_mail_pump(&self, socket: &WebSocket) -> Result<()> {
        if socket_open(socket)
            && SocketAttachment::read(socket)?
                .is_some_and(|a| a.pending_mail_drains.has_active_drains())
        {
            let runtime = self
                .runtime
                .lock()
                .await
                .clone()
                .ok_or_else(|| worker::Error::RustError("missing mail runtime".into()))?;
            self.pump.ensure_pump_running(&runtime, socket, false)?;
        }
        Ok(())
    }

    pub(super) async fn flush_ready_mail(&self, runtime: &OrgRuntime) {
        let ready = std::mem::take(
            &mut *self
                .mail_pushes
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        );
        let retired = std::mem::take(
            &mut *self
                .mail_retirements
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        );
        let backlogs = std::mem::take(
            &mut *self
                .mail_backlogs
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        );
        for machine in retired {
            for socket in self.pump.state.get_websockets_with_tag(machine.as_str()) {
                if let Err(error) = self.resume_deferred_mail(runtime, &socket, true).await {
                    worker::console_warn!("central delivery refill failed: {error}");
                    let _ =
                        self.pump
                            .close_machine_link(&socket, 1011, Some("central unavailable"));
                }
            }
        }
        for backlog in backlogs {
            for socket in self
                .pump
                .state
                .get_websockets_with_tag(backlog.machine_id.as_str())
            {
                if !socket_open(&socket) {
                    continue;
                }
                if let Err(error) = self
                    .pump
                    .start_moved(runtime, &socket, &backlog.central_session_id)
                    .await
                {
                    worker::console_warn!("central backlog refill failed: {error}");
                    let _ =
                        self.pump
                            .close_machine_link(&socket, 1011, Some("central unavailable"));
                } else if self.arm_mail_pump(&socket).await.is_err() {
                    let _ =
                        self.pump
                            .close_machine_link(&socket, 1011, Some("central unavailable"));
                }
            }
        }
        for message in ready {
            for socket in self
                .pump
                .state
                .get_websockets_with_tag(message.machine_id.as_str())
            {
                if !socket_open(&socket) {
                    continue;
                }
                let offered = self
                    .pump
                    .offer_windowed_mail(
                        runtime,
                        &socket,
                        &message.message_id,
                        Some(REMOTE_WORKSPACE_RETRY_ATTEMPTS),
                        None,
                    )
                    .await;
                let result = match offered {
                    Ok(OfferStep::LinkClosed) => continue,
                    Ok(_) => self.resume_deferred_mail(runtime, &socket, false).await,
                    Err(error) => Err(error),
                };
                if let Err(error) = result {
                    worker::console_warn!("central delivery offer failed: {error}");
                    let _ =
                        self.pump
                            .close_machine_link(&socket, 1011, Some("central unavailable"));
                }
            }
        }
    }

    pub(super) async fn resume_deferred_mail(
        &self,
        runtime: &OrgRuntime,
        socket: &WebSocket,
        retirement_observed: bool,
    ) -> Result<()> {
        if !socket_open(socket) {
            return Ok(());
        }
        let needs_scan = {
            let _turn = runtime.runtime().take_central_turn_for_admission().await;
            let Some(mut attachment) = SocketAttachment::read(socket)? else {
                return self.pump.close_machine_link(
                    socket,
                    1008,
                    Some("connection identity missing"),
                );
            };
            if !retirement_observed && !attachment.mail_offers.has_deferred() {
                return Ok(());
            }
            let checked = runtime
                .refill_deferred_mail_in_held_turn(
                    &attachment.authority,
                    &mut attachment.mail_offers,
                    retirement_observed,
                )
                .await;
            let outcome = match checked {
                Ok(outcome) => outcome,
                Err(failure) => {
                    worker::console_warn!("central could not inspect deferred mail: {failure}");
                    return self
                        .pump
                        .close_machine_link(socket, 1011, Some("central unavailable"));
                }
            };
            if outcome.released_any || outcome.scan_deferred {
                super::workspace_socket_attachment::mutate_pending_mail_drains(
                    socket,
                    Some(attachment.mail_offers),
                    |drains| {
                        if outcome.scan_deferred {
                            drains.deferred_direct_active = true;
                            drains.deferred_direct_cursor = None;
                            drains.deferred_direct_epoch =
                                drains.deferred_direct_epoch.wrapping_add(1);
                        }
                    },
                )?;
            }
            outcome.scan_deferred
        };
        if needs_scan {
            self.pump.start_deferred(runtime, socket).await?;
            self.arm_mail_pump(socket).await?;
        }
        Ok(())
    }
}
#[derive(PartialEq, Eq)]
pub(super) enum OfferStep {
    Continue,
    DirectDeferred,
    RemoteWorkspaceUnavailable,
    LinkClosed,
}

pub(super) struct PumpGuard {
    active: Arc<Mutex<BTreeSet<String>>>,
    tag: String,
}

impl Drop for PumpGuard {
    fn drop(&mut self) {
        self.active
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.tag);
    }
}

#[derive(Clone)]
pub(super) struct WelcomeMailPump {
    pub(super) state: Arc<SendWrapper<State>>,
    pub(super) pending_mac_calls: PendingMacCalls,
    pub(super) mail_offers: WorkerMailOffers,
}

impl WelcomeMailPump {
    pub(super) fn close_machine_link(
        &self,
        socket: &WebSocket,
        code: u16,
        reason: Option<&str>,
    ) -> Result<()> {
        if let Some(tag) = socket_tag(&self.state, socket) {
            self.mail_offers.forget(&tag);
        }
        self.pending_mac_calls
            .close(&self.state, socket, code, reason)
    }

    pub(super) async fn offer_windowed_mail(
        &self,
        runtime: &OrgRuntime,
        socket: &WebSocket,
        message_id: &MessageId,
        budget: Option<u8>,
        fallback: Option<&fleet_contracts::mail_link::WelcomeRawCursor>,
    ) -> Result<OfferStep> {
        let Some(tag) = socket_tag(&self.state, socket) else {
            return Ok(OfferStep::LinkClosed);
        };
        // A live hint before Welcome is covered by the backlog that follows it.
        if !self.mail_offers.can_offer(&tag) {
            return Ok(OfferStep::Continue);
        }
        let _turn = runtime.runtime().take_central_turn_for_admission().await;
        if !socket_open(socket) {
            return Ok(OfferStep::LinkClosed);
        }
        let (current, prepared) = loop {
            let Some(mut snapshot) = SocketAttachment::read(socket)? else {
                self.close_machine_link(socket, 1008, Some("connection identity missing"))?;
                return Ok(OfferStep::LinkClosed);
            };
            let prepared = runtime
                .prepare_mail_offer_in_held_turn(
                    &snapshot.authority,
                    message_id,
                    &mut snapshot.mail_offers,
                    snapshot.mac_vocabulary,
                )
                .await;
            if !socket_open(socket) {
                return Ok(OfferStep::LinkClosed);
            }
            let Some(mut current) = SocketAttachment::read(socket)? else {
                self.close_machine_link(socket, 1008, Some("connection identity missing"))?;
                return Ok(OfferStep::LinkClosed);
            };
            if current.authority != snapshot.authority {
                continue;
            }
            // Call completions can update their ledger while the store is
            // awaited. Save only the mailbox decision into the latest snapshot.
            current.mail_offers = snapshot.mail_offers;
            break (current, prepared);
        };
        let outcome = match prepared {
            Ok(PreparedMailOffer::Ready(encoded)) => {
                if let Err(error) = current.save(socket) {
                    worker::console_warn!("central could not save the socket mail claims: {error}");
                    self.close_machine_link(socket, 1011, Some("central unavailable"))?;
                    return Ok(OfferStep::LinkClosed);
                }
                #[cfg(feature = "test-support")]
                let fail_send = runtime.take_mail_offer_write_failure();
                #[cfg(not(feature = "test-support"))]
                let fail_send = false;
                LiveOfferOutcome::from_write(
                    !fail_send
                        && socket_open(socket)
                        && write_central_text(socket, encoded).is_ok(),
                )
            }
            Ok(PreparedMailOffer::NotOffered(reason)) => {
                current.save(socket)?;
                LiveOfferOutcome::DefinitivelyNotOffered(reason)
            }
            Ok(PreparedMailOffer::RemoteWorkspaceUnavailable) => {
                if let Some(attempts) = budget {
                    super::workspace_socket_attachment::mutate_pending_mail_drains(
                        socket,
                        None,
                        |d| {
                            d.retries.record_remote_retry(
                                message_id.clone(),
                                fallback.cloned(),
                                attempts,
                                runtime.runtime().clock().now().unix_millis(),
                            )
                        },
                    )?;
                }
                return Ok(OfferStep::RemoteWorkspaceUnavailable);
            }
            Ok(PreparedMailOffer::AuthorityLapsed(cause)) => {
                self.close_machine_link(socket, cause.code(), None)?;
                return Ok(OfferStep::LinkClosed);
            }
            Err(failure) => {
                worker::console_warn!("central could not prepare a mail offer: {failure}");
                self.close_machine_link(socket, 1011, Some("central unavailable"))?;
                return Ok(OfferStep::LinkClosed);
            }
        };
        match outcome {
            LiveOfferOutcome::DefinitivelyNotOffered(
                central_link_protocol::NotOffered::Deferred,
            ) => Ok(OfferStep::DirectDeferred),
            LiveOfferOutcome::Offered | LiveOfferOutcome::DefinitivelyNotOffered(_) => {
                Ok(OfferStep::Continue)
            }
            LiveOfferOutcome::Ambiguous => {
                self.close_machine_link(socket, 1011, Some("mail delivery outcome unknown"))?;
                Ok(OfferStep::LinkClosed)
            }
        }
    }
}

#[cfg(feature = "test-support")]
pub(super) async fn hold_welcome(runtime: &OrgRuntime, point: fleet_runtime::PausePoint) {
    runtime
        .runtime()
        .pause_points()
        .reached_central(point)
        .await;
}

/// R40/V32 renewal on the open hibernating socket. A renewed connection's
/// attachment replaces the old one, so a restored socket carries the renewed
/// expiry; on refusal the old attachment and its expiry stand.
pub(super) async fn renew(
    socket: &WebSocket,
    runtime: &OrgRuntime,
    attachment: &MachineConnectionAttachment,
    token: &str,
    reply_turns: &fleet_runtime::ReplyTurns,
) -> Result<(
    central_link_protocol::TokenRenewalResult,
    Option<RenewalTermination>,
    Option<collaboration_central_core::ValidatedMachineConnection>,
)> {
    use central_link_protocol::{TokenRenewalRefusal, TokenRenewalResult};
    let refused = |reason| (TokenRenewalResult::Refused { reason }, None, None);
    Ok(
        match runtime
            .renew_for_writer(attachment, token, reply_turns)
            .await
        {
            Ok(Ok(renewed)) => {
                let Some(effective_expires_at) = chrono::DateTime::from_timestamp(
                    renewed.connection.effective_expires_at().0,
                    0,
                ) else {
                    return Ok(refused(TokenRenewalRefusal::CentralUnavailable));
                };
                let Some(mut current) = SocketAttachment::read(socket)? else {
                    return Ok(refused(TokenRenewalRefusal::CentralUnavailable));
                };
                // A registration may have completed while the authority turn was awaited.
                current.authority = renewed.connection.attachment();
                current.save(socket)?;
                (
                    TokenRenewalResult::Renewed {
                        effective_expires_at,
                        central_time: renewed.central_time,
                    },
                    None,
                    Some(renewed.connection),
                )
            }
            Ok(Err(refusal)) => {
                let (reason, termination) = project_renewal_refusal(refusal);
                (TokenRenewalResult::Refused { reason }, termination, None)
            }
            Err(_) => refused(TokenRenewalRefusal::CentralUnavailable),
        },
    )
}
