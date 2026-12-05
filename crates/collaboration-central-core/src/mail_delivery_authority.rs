//! Central turns and authority for the job's mailbox operations.
use crate::{WorkspaceCaller, WorkspaceRuntime};
use central_link_protocol::{
    DataFrame, DeliveryMessage, LinkFrame, NotOffered, SocketDirectMailOffers, TimeLeft,
    encode_central_egress,
};
use central_storage::StoreFailure;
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
        let _turn = self.execution.take_central_turn().await;
        self.windowed_welcome_page_in_held_turn(attachment, cursor, session_filter)
            .await
    }

    pub async fn windowed_welcome_page_in_held_turn(
        &self,
        attachment: &MachineConnectionAttachment,
        cursor: Option<&WelcomeDeliveryCursor>,
        session_filter: Option<&workspace_ids::CentralSessionId>,
    ) -> Result<WelcomeDeliveryPage, StoreFailure> {
        if let Err(refusal) = self.restore_live_authority_held(attachment).await? {
            return Ok(WelcomeDeliveryPage::AuthorityLapsed(refusal.close));
        }
        let now = self.execution.now()?;
        let mut after = cursor.cloned();
        let mut admitted = Vec::new();
        loop {
            let page = self
                .direct_messages
                .read_offer_page(fleet_mail::OfferPageLookup {
                    recipient: attachment.machine_id().clone(),
                    after: after.clone(),
                    now,
                    session_filter: session_filter.cloned(),
                })
                .await
                .map_err(StoreFailure::from)?;
            let raw_len = page.len();
            let last_cursor = page
                .last()
                .map(fleet_contracts::mail_link::WindowedDelivery::cursor);
            for delivery in page {
                if crate::workspace_collaboration_checkpoints::admit_mail_delivery_held(
                    &self.execution,
                    &delivery.message,
                    None,
                )
                .await?
                {
                    admitted.push(delivery);
                    if admitted.len() == fleet_contracts::mail_link::WELCOME_PAGE_SIZE {
                        return Ok(WelcomeDeliveryPage::Ready(admitted));
                    }
                }
            }
            if raw_len < fleet_contracts::mail_link::WELCOME_PAGE_SIZE {
                break;
            }
            let Some(next_cursor) = last_cursor else {
                break;
            };
            after = Some(next_cursor);
        }
        Ok(WelcomeDeliveryPage::Ready(admitted))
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
            let queued = self
                .direct_messages
                .read_offer(fleet_mail::DirectOfferLookup {
                    message_id: message.clone(),
                    recipient: attachment.machine_id().clone(),
                    now: inside_window,
                })
                .await
                .map_err(StoreFailure::from)?;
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
        let _turn = self.execution.take_central_turn().await;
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
        let offer = self
            .direct_messages
            .read_offer(fleet_mail::DirectOfferLookup {
                message_id: message_id.clone(),
                recipient: attachment.machine_id().clone(),
                now,
            })
            .await
            .map_err(StoreFailure::from)?;
        Ok(match offer {
            Some(offer) => {
                if !crate::workspace_collaboration_checkpoints::admit_mail_delivery_held(
                    &self.execution,
                    &offer.message,
                    Some(&offer.sender),
                )
                .await?
                {
                    return Ok(WindowedDeliveryDecision::Ineligible);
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
        let _turn = self.execution.take_central_turn().await;
        fleet_mail::queued_for_session_held(self.execution.statement_host(), session).await
    }
}
