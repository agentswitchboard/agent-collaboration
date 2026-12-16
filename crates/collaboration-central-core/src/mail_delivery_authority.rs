//! Central turns and authority for the job's mailbox operations.
use crate::{
    WorkspaceCaller, WorkspaceRuntime, welcome_scan_policy::WelcomeScan,
    workspace_collaboration_checkpoints::MailAdmissionFailure,
};
use central_link_protocol::{
    DataFrame, DeliveryMessage, LinkFrame, NotOffered, SocketDirectMailOffers, TimeLeft,
    encode_central_egress,
};
use central_storage::StoreFailure;
use fleet_contracts::mail_link::{
    WELCOME_MAX_SCAN_PAGES, WELCOME_PAGE_SIZE, WelcomeRawCursor, WelcomeScanOutcome,
};
use fleet_contracts::{
    MachineConnectionAttachment,
    mail_link::{
        MachineLinkCloseCode, MailReceiptSettlement, WelcomeDeliveryCursor, WelcomeDeliveryPage,
        WindowedDeliveryDecision,
    },
};
use fleet_runtime_ports::{CentralStore, WorkspaceStores};
use workspace_ids::{MessageId, SessionRef};
use workspace_model::{
    RefusalReason, Timestamp,
    central_mail::{MessageBody, MessageStatus, SessionQueue},
};

pub enum PreparedMailOffer {
    Ready(central_link_protocol::CentralEgress),
    NotOffered(NotOffered),
    RemoteWorkspaceUnavailable,
    AuthorityLapsed(MachineLinkCloseCode),
}

/// Result of rechecking socket direct-mail claims inside the held Central turn.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct MailRefillOutcome {
    /// True when at least one obsolete or durably retired claim was released.
    pub released_any: bool,
    /// True when deferred direct mail should now be scanned for this socket.
    pub scan_deferred: bool,
}

impl<Host: CentralStore, Stores: WorkspaceStores> WorkspaceRuntime<Host, Stores> {
    pub async fn apply_delivery_receipt(
        &self,
        connection: &MachineConnectionAttachment,
        message_id: &MessageId,
        receipt: impl Into<fleet_mail::MailReceiptPayload>,
    ) -> Result<MailReceiptSettlement, StoreFailure> {
        let result = self
            .settle_receipt(connection, message_id, receipt.into())
            .await;
        #[cfg(feature = "test-support")]
        if matches!(&result, Ok(MailReceiptSettlement::Applied)) {
            self.execution
                .pause_points()
                .reached_engine(
                    fleet_runtime::PausePoint::AfterEngineCommit,
                    message_id.as_str(),
                )
                .await;
        }
        if matches!(
            &result,
            Ok(MailReceiptSettlement::Applied) | Err(StoreFailure::AnswerLost)
        ) {
            let _ = self.after_event().await;
        }
        result
    }

    async fn settle_receipt(
        &self,
        connection: &MachineConnectionAttachment,
        message_id: &MessageId,
        receipt: fleet_mail::MailReceiptPayload,
    ) -> Result<MailReceiptSettlement, StoreFailure> {
        let _turn = self.execution.take_central_turn().await;
        if connection.organization_id() != self.execution.organization() {
            return Ok(MailReceiptSettlement::AuthorityLapsed(
                MachineLinkCloseCode::Inactive,
            ));
        }
        fleet_machine_login::link_authority::validate_shape(connection)?;
        let time = self
            .machine_login_time(connection.organization_id())
            .await?;
        let receipt = match self
            .machine_login_service()
            .restore_receipt(connection, time, message_id.clone(), receipt)
            .await?
        {
            Ok(restored) => restored,
            Err(refusal) => return Ok(MailReceiptSettlement::AuthorityLapsed(refusal.close)),
        };
        let ids = self.execution.shared_ids();
        #[cfg(feature = "test-support")]
        self.execution
            .pause_points()
            .reached_central(fleet_runtime::PausePoint::BeforeReceiptTransaction)
            .await;

        let applied = self
            .direct_messages
            .apply_receipt(receipt, ids)
            .await
            .map_err(StoreFailure::from)?;
        Ok(match applied {
            fleet_mail::ApplyReceipt::Applied {
                ready,
                retired_recipient,
            } => {
                if let Some(machine) = retired_recipient {
                    (self.mail_claim_retired)(machine);
                }
                if let Some(ready) = ready {
                    (self.mail_delivery_ready)(ready);
                }
                MailReceiptSettlement::Applied
            }
            fleet_mail::ApplyReceipt::Stop(result) => MailReceiptSettlement::Stop(result),
            fleet_mail::ApplyReceipt::AuthorityLapsed(cause) => {
                MailReceiptSettlement::AuthorityLapsed(cause)
            }
        })
    }

    /// Read the next page of direct and system messages with an open window.
    pub async fn windowed_welcome_page(
        &self,
        attachment: &MachineConnectionAttachment,
        cursor: Option<&WelcomeDeliveryCursor>,
    ) -> Result<WelcomeDeliveryPage, StoreFailure> {
        self.windowed_welcome_page_for_session(attachment, cursor, None)
            .await
    }

    /// Read the next page of queued messages for `attachment`, optionally scoped to
    /// one moved `CentralSessionId` so unchanged sessions on the same machine are
    /// not re-offered.
    pub async fn windowed_welcome_page_for_session(
        &self,
        attachment: &MachineConnectionAttachment,
        cursor: Option<&WelcomeDeliveryCursor>,
        session_filter: Option<&workspace_ids::CentralSessionId>,
    ) -> Result<WelcomeDeliveryPage, StoreFailure> {
        self.windowed_welcome_page_in_held_turn(attachment, cursor, session_filter)
            .await
    }

    pub async fn windowed_welcome_page_in_held_turn(
        &self,
        attachment: &MachineConnectionAttachment,
        cursor: Option<&WelcomeDeliveryCursor>,
        session_filter: Option<&workspace_ids::CentralSessionId>,
    ) -> Result<WelcomeDeliveryPage, StoreFailure> {
        let raw = cursor.map(|key| WelcomeRawCursor {
            created_at: fleet_runtime_ports::stored_values::format_utc_millis(key.created_at),
            message_id: key.message_id.to_string(),
        });
        Ok(
            match self
                .windowed_welcome_scan_page_in_held_turn(
                    attachment,
                    raw.as_ref(),
                    session_filter,
                    false,
                )
                .await?
            {
                WelcomeScanOutcome::Ready(page) => WelcomeDeliveryPage::Ready(page.deliveries),
                WelcomeScanOutcome::AuthorityLapsed(code) => {
                    WelcomeDeliveryPage::AuthorityLapsed(code)
                }
            },
        )
    }

    pub async fn windowed_welcome_scan_page_in_held_turn(
        &self,
        attachment: &MachineConnectionAttachment,
        cursor: Option<&WelcomeRawCursor>,
        session_filter: Option<&workspace_ids::CentralSessionId>,
        direct_only: bool,
    ) -> Result<WelcomeScanOutcome, StoreFailure> {
        if let Err(refusal) = self.restore_live_authority_held(attachment).await? {
            return Ok(WelcomeScanOutcome::AuthorityLapsed(refusal.close));
        }
        let now = self.execution.now()?;
        let mut scan = WelcomeScan::default();
        scan.page.next_cursor = cursor.cloned();
        for _ in 0..WELCOME_MAX_SCAN_PAGES {
            let page = self
                .direct_messages
                .read_offer_page(fleet_mail::OfferPageLookup {
                    recipient: attachment.machine_id().clone(),
                    after: scan.page.next_cursor.clone(),
                    now,
                    session_filter: session_filter.cloned(),
                })
                .await?;
            scan.page.skipped_corrupt += page.skipped_corrupt;
            let short = page.raw_count < WELCOME_PAGE_SIZE;
            for entry in page.deliveries {
                let last = short && Some(&entry.cursor) == page.next_cursor.as_ref();
                let decision =
                    if !WelcomeScan::accepts_body(direct_only, &entry.delivery.message.body) {
                        Ok(false)
                    } else {
                        self.admit_mail(&entry.delivery.message, None).await
                    };
                if scan.admit(entry, decision, last)? {
                    return Ok(WelcomeScanOutcome::Ready(scan.page));
                }
            }
            if short || page.next_cursor.is_none() {
                scan.page.exhausted = true;
                scan.page.next_cursor = None;
                break;
            }
            scan.page.next_cursor = page.next_cursor;
        }
        Ok(WelcomeScanOutcome::Ready(scan.page))
    }

    async fn admit_mail(
        &self,
        message: &workspace_model::central_mail::MessageRecord,
        sender: Option<&workspace_model::ResolvedSender>,
    ) -> Result<bool, MailAdmissionFailure> {
        #[cfg(feature = "test-support")]
        {
            let mut fault = self
                .mail_admission_failure
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if fault.targets.contains(&message.message_id) || (fault.live && sender.is_some()) {
                fault.calls += 1;
                if fault.remaining > 0 {
                    fault.remaining -= 1;
                    return Err(if fault.remote {
                        MailAdmissionFailure::RemoteWorkspaceUnavailable
                    } else {
                        MailAdmissionFailure::CentralUnavailable(StoreFailure::Unavailable)
                    });
                }
            }
        }
        crate::workspace_collaboration_checkpoints::admit_mail_delivery_held(
            &self.execution,
            message,
            sender,
        )
        .await
    }

    /// Prepare the exact bytes, then claim the direct row. The caller owns this
    /// socket until its first write attempt in the same organization turn.
    pub async fn prepare_mail_offer_in_held_turn(
        &self,
        attachment: &MachineConnectionAttachment,
        message_id: &MessageId,
        offers: &mut SocketDirectMailOffers,
    ) -> Result<PreparedMailOffer, StoreFailure> {
        let decision = match self
            .read_mail_offer_in_held_turn(attachment, message_id, self.execution.now()?)
            .await
        {
            Err(StoreFailure::Unavailable | StoreFailure::AnswerLost) => {
                self.read_mail_offer_in_held_turn(attachment, message_id, self.execution.now()?)
                    .await?
            }
            result => result?,
        };
        let delivery = match decision {
            WindowedDeliveryDecision::RemoteWorkspaceUnavailable => {
                return Ok(PreparedMailOffer::RemoteWorkspaceUnavailable);
            }
            WindowedDeliveryDecision::Ready(delivery) => delivery,
            WindowedDeliveryDecision::Ineligible => {
                return Ok(PreparedMailOffer::NotOffered(NotOffered::NoLongerQueued));
            }
            WindowedDeliveryDecision::AuthorityLapsed(cause) => {
                return Ok(PreparedMailOffer::AuthorityLapsed(cause));
            }
        };
        let now = self.execution.now()?;
        let time_left = if matches!(delivery.message.body, MessageBody::Direct { .. }) {
            let Some(time_left) =
                TimeLeft::at_handoff(delivery.message.created_at, delivery.expires_at, now)
            else {
                return Ok(PreparedMailOffer::NotOffered(NotOffered::NoLongerQueued));
            };
            Some(time_left)
        } else {
            if now >= delivery.expires_at {
                return Ok(PreparedMailOffer::NotOffered(NotOffered::NoLongerQueued));
            }
            None
        };
        let encoded = encode_central_egress(&LinkFrame::Data(DataFrame::Deliver {
            message: Box::new(DeliveryMessage::from(*delivery.message)),
            sender: delivery.sender,
            time_left,
            target_generation: delivery.target_generation,
        }))
        .map_err(|_| StoreFailure::Unavailable)?;
        if self.execution.now()?.timestamp() >= attachment.effective_expires_at().0 {
            return Ok(PreparedMailOffer::AuthorityLapsed(
                MachineLinkCloseCode::Expired,
            ));
        }
        if time_left.is_some()
            && let Err(reason) =
                offers.claim(message_id, delivery.expires_at, delivery.target_generation)
        {
            return Ok(PreparedMailOffer::NotOffered(reason));
        }
        Ok(PreparedMailOffer::Ready(encoded))
    }

    /// A passed wall-clock cutoff can move back into the future. Recheck a
    /// claim at a timestamp inside its original window, so only durable
    /// settlement, removal, or route/generation departure can make the claim
    /// obsolete. An old hint cannot release a newly claimed current generation
    /// of the same message ID.
    pub async fn refill_deferred_mail_in_held_turn(
        &self,
        attachment: &MachineConnectionAttachment,
        offers: &mut SocketDirectMailOffers,
        retirement_observed: bool,
    ) -> Result<MailRefillOutcome, StoreFailure> {
        if !retirement_observed && offers.take_deferred() {
            return Ok(MailRefillOutcome {
                released_any: false,
                scan_deferred: true,
            });
        }
        let now = self.execution.now()?;
        let candidates = offers
            .retirement_candidates(now, retirement_observed)
            .map(|(message, cutoff, generation)| (message.clone(), cutoff, generation))
            .collect::<Vec<_>>();
        let mut released_any = false;
        for (message, cutoff, claimed_generation) in candidates {
            let Some(inside_window) = cutoff.checked_sub_signed(chrono::TimeDelta::milliseconds(1))
            else {
                continue;
            };
            let queued = match self
                .direct_messages
                .read_offer(fleet_mail::DirectOfferLookup {
                    message_id: message.clone(),
                    recipient: attachment.machine_id().clone(),
                    now: inside_window,
                })
                .await
            {
                Err(fleet_mail::DirectReadFailure::Corrupt { reason }) => {
                    tracing::warn!(?reason, "releasing corrupt direct claim");
                    None
                }
                other => other?,
            };
            let still_current = queued
                .as_ref()
                .is_some_and(|offer| offer.target_generation == claimed_generation);
            if !still_current && offers.release_for_generation(&message, claimed_generation) {
                released_any = true;
            }
        }
        Ok(MailRefillOutcome {
            released_any,
            scan_deferred: offers.take_deferred(),
        })
    }

    /// Re-observe the durable row, including after a page was listed.
    pub async fn prepare_windowed_delivery(
        &self,
        attachment: &MachineConnectionAttachment,
        message_id: &MessageId,
    ) -> Result<WindowedDeliveryDecision, StoreFailure> {
        self.read_mail_offer_in_held_turn(attachment, message_id, self.execution.now()?)
            .await
    }

    async fn read_mail_offer_in_held_turn(
        &self,
        attachment: &MachineConnectionAttachment,
        message_id: &MessageId,
        now: Timestamp,
    ) -> Result<WindowedDeliveryDecision, StoreFailure> {
        if let Err(refusal) = self.restore_live_authority_held(attachment).await? {
            return Ok(WindowedDeliveryDecision::AuthorityLapsed(refusal.close));
        }
        #[cfg(feature = "test-support")]
        if self
            .mail_offer_read_failure
            .swap(false, std::sync::atomic::Ordering::Relaxed)
        {
            return Err(StoreFailure::Unavailable);
        }
        let offer = match self
            .direct_messages
            .read_offer(fleet_mail::DirectOfferLookup {
                message_id: message_id.clone(),
                recipient: attachment.machine_id().clone(),
                now,
            })
            .await
        {
            Err(fleet_mail::DirectReadFailure::Corrupt { reason }) => {
                tracing::warn!(?reason, "skipping corrupt mail offer");
                None
            }
            other => other?,
        };
        Ok(match offer {
            Some(offer) => {
                match self.admit_mail(&offer.message, Some(&offer.sender)).await {
                    Ok(true) => {}
                    Ok(false) => return Ok(WindowedDeliveryDecision::Ineligible),
                    Err(MailAdmissionFailure::Corrupt(reason)) => {
                        tracing::warn!(?reason, "skipping corrupt mail admission");
                        return Ok(WindowedDeliveryDecision::Ineligible);
                    }
                    Err(MailAdmissionFailure::RemoteWorkspaceUnavailable) => {
                        tracing::warn!("remote mail source unavailable");
                        return Ok(WindowedDeliveryDecision::RemoteWorkspaceUnavailable);
                    }
                    Err(MailAdmissionFailure::CentralUnavailable(error)) => return Err(error),
                }
                WindowedDeliveryDecision::Ready(fleet_contracts::mail_link::ResolvedMailDelivery {
                    message: Box::new(offer.message),
                    sender: offer.sender,
                    expires_at: offer.cutoff,
                    target_generation: offer.target_generation,
                })
            }
            None => WindowedDeliveryDecision::Ineligible,
        })
    }

    pub(crate) async fn direct_message_status(
        &self,
        caller: &WorkspaceCaller,
        message_id: &MessageId,
    ) -> Result<Result<MessageStatus, RefusalReason>, crate::ApplyingRequestFailure> {
        let _turn = self.execution.take_central_turn().await;
        let checked = match self.authenticate_request_session(caller).await? {
            Ok(actor) => actor,
            Err(reason) => return Ok(Err(reason)),
        };
        if let Err(refusal) = self
            .access()
            .admit_workspace(
                self,
                caller.caller(),
                caller.connection().attachment_ref(),
                None,
            )
            .await?
        {
            return crate::applying_request_failure::applying_refusal(refusal, Err);
        }
        let (actor, confirmation) = match checked {
            Some(session) => (Some(session.actor), session.confirmation),
            None => (
                self.access().existing_caller_actor(caller.caller()).await?,
                None,
            ),
        };
        let Some(actor) = actor else {
            return Ok(Ok(MessageStatus::NotFound {}));
        };
        let applied = self
            .direct_messages
            .settle_and_read_status(fleet_mail::OwnedDirectStatus {
                message_id: message_id.clone(),
                sender: actor,
                clock: self.execution.shared_clock(),
                ids: self.execution.shared_ids(),
                confirmation,
            })
            .await
            .map_err(StoreFailure::from)?;
        if let Some(machine) = applied.retired_recipient {
            (self.mail_claim_retired)(machine);
        }
        if let Some(ready) = applied.ready {
            (self.mail_delivery_ready)(ready);
        }
        Ok(Ok(applied.status))
    }

    /// Reads queued messages without consuming them, in stable message-UUIDv7 order.
    pub async fn queued_for_session(
        &self,
        session: &SessionRef,
    ) -> Result<SessionQueue, StoreFailure> {
        fleet_mail::queued_for_session_held(self.execution.statement_host(), session).await
    }
}

#[cfg(feature = "test-support")]
#[derive(Default)]
pub(crate) struct AdmissionFault {
    targets: Vec<MessageId>,
    live: bool,
    remote: bool,
    remaining: usize,
    calls: usize,
}

#[cfg(feature = "test-support")]
impl<Host: CentralStore, Stores: WorkspaceStores> WorkspaceRuntime<Host, Stores> {
    pub fn fail_mail_admissions(&self, targets: Vec<MessageId>, remote: bool, remaining: usize) {
        *self
            .mail_admission_failure
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = AdmissionFault {
            live: targets.is_empty(),
            targets,
            remote,
            remaining,
            calls: 0,
        };
    }
    pub fn mail_admission_count(&self) -> usize {
        self.mail_admission_failure
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .calls
    }
}
