//! Cooperative mail continuation owned by the native socket loop.
use super::{
    MachineWriter, Runtime, ValidatedMachineConnection,
    link_io::{LinkWrites, OfferStep, offer_windowed_delivery},
};
use central_link_protocol::SocketDirectMailOffers;
use collaboration_central_core::welcome_scan_policy::RemoteRetries;
use fleet_contracts::mail_link::{
    REMOTE_WORKSPACE_RETRY_ATTEMPTS, WELCOME_MAX_SYNC_STEPS, WelcomeRawCursor, WelcomeScanOutcome,
};
use workspace_ids::{CentralSessionId, MessageId};
use workspace_model::central_mail::MessageBody;

#[derive(Default)]
pub(super) struct PendingWelcomeDrains {
    initial_welcome: Option<WelcomeRawCursor>,
    moved_backlogs: Vec<(CentralSessionId, Option<WelcomeRawCursor>, u64)>,
    deferred_direct: Option<Option<WelcomeRawCursor>>,
    retries: RemoteRetries,
    remote_retry_ready: bool,
    overflow_scan: Option<(WelcomeRawCursor, Option<u8>)>,
}

struct MailSocket<'a> {
    socket: &'a mut MachineWriter,
    writes: &'a LinkWrites<'a>,
    runtime: &'a Runtime,
    connection: &'a ValidatedMachineConnection,
    offers: &'a mut SocketDirectMailOffers,
}

impl MailSocket<'_> {
    async fn offer(&mut self, id: &MessageId) -> OfferStep {
        offer_windowed_delivery(
            self.socket,
            self.writes,
            self.runtime,
            self.connection,
            self.offers,
            id,
        )
        .await
    }

    async fn send_welcome_backlog_bounded(
        &mut self,
        retries: &mut RemoteRetries,
        mut cursor: Option<WelcomeRawCursor>,
        session: Option<&CentralSessionId>,
        direct_only: bool,
        budget: Option<u8>,
        steps: usize,
    ) -> Result<Option<WelcomeRawCursor>, ()> {
        for _ in 0..steps {
            let result = tokio::select! {
                biased;
                ()=self.writes.stop.cancelled()=>{self.writes.close_if_authority_cancelled(self.socket).await;return Err(());}
                ()=self.writes.replaced.cancelled()=>{self.writes.close_if_authority_cancelled(self.socket).await;return Err(());}
                page=self.runtime.windowed_welcome_scan_page_in_held_turn(self.connection.attachment_ref(),cursor.as_ref(),session,direct_only)=>page,
            };
            let page = match result {
                Ok(WelcomeScanOutcome::Ready(page)) => page,
                Ok(WelcomeScanOutcome::AuthorityLapsed(cause)) => {
                    self.writes.close_authority(self.socket, cause).await;
                    return Err(());
                }
                Err(_) => return Err(()),
            };
            let now_ms = self.runtime.runtime().clock().now().unix_millis();
            retries.record_scan(&page, cursor.as_ref(), budget, now_ms);
            for row in page.deliveries {
                let id = &row.message.message_id;
                if self.offers.has_deferred()
                    && matches!(row.message.body, MessageBody::Direct { .. })
                    && !self.offers.is_claimed(id)
                {
                    continue;
                }
                match self.offer(id).await {
                    OfferStep::LinkClosed => return Err(()),
                    OfferStep::RemoteWorkspaceUnavailable => {
                        if let Some(attempts) = budget {
                            retries.record_remote_retry(
                                id.clone(),
                                cursor.clone(),
                                attempts,
                                now_ms,
                            );
                        }
                    }
                    OfferStep::Continue | OfferStep::DirectDeferred => {}
                }
            }
            cursor = page.next_cursor;
            if page.exhausted {
                return Ok(None);
            }
        }
        Ok(cursor)
    }
}

const FRESH: Option<u8> = Some(REMOTE_WORKSPACE_RETRY_ATTEMPTS);

impl PendingWelcomeDrains {
    pub(super) fn has_runnable_work(&self) -> bool {
        self.initial_welcome.is_some()
            || !self.moved_backlogs.is_empty()
            || self.deferred_direct.is_some()
            || self.overflow_scan.is_some()
            || self.remote_retry_ready
    }

    pub(super) fn on_frame(&mut self, now_ms: i64) {
        self.remote_retry_ready = self.retries.is_retry_due(now_ms);
    }

    pub(super) fn live(&mut self, step: OfferStep, id: MessageId, now_ms: i64) -> bool {
        if step == OfferStep::RemoteWorkspaceUnavailable {
            self.retries
                .record_remote_retry(id, None, REMOTE_WORKSPACE_RETRY_ATTEMPTS, now_ms);
        }
        step != OfferStep::LinkClosed
    }

    pub(super) async fn start_deferred(
        &mut self,
        socket: &mut MachineWriter,
        writes: &LinkWrites<'_>,
        runtime: &Runtime,
        connection: &ValidatedMachineConnection,
        offers: &mut SocketDirectMailOffers,
    ) -> bool {
        let mut link = MailSocket {
            socket,
            writes,
            runtime,
            connection,
            offers,
        };
        let Ok(next) = link
            .send_welcome_backlog_bounded(
                &mut self.retries,
                None,
                None,
                true,
                FRESH,
                WELCOME_MAX_SYNC_STEPS,
            )
            .await
        else {
            return false;
        };
        self.deferred_direct = next.map(Some);
        true
    }

    pub(super) async fn start(
        &mut self,
        socket: &mut MachineWriter,
        writes: &LinkWrites<'_>,
        runtime: &Runtime,
        connection: &ValidatedMachineConnection,
        offers: &mut SocketDirectMailOffers,
        session: Option<CentralSessionId>,
    ) -> bool {
        let mut link = MailSocket {
            socket,
            writes,
            runtime,
            connection,
            offers,
        };
        let Ok(next) = link
            .send_welcome_backlog_bounded(
                &mut self.retries,
                None,
                session.as_ref(),
                false,
                FRESH,
                WELCOME_MAX_SYNC_STEPS,
            )
            .await
        else {
            return false;
        };
        if let Some(session) = session {
            let mut epoch = 0;
            self.moved_backlogs.retain(|(key, _, prior)| {
                if key == &session {
                    epoch = prior.wrapping_add(1);
                    false
                } else {
                    true
                }
            });
            if next.is_some() {
                self.moved_backlogs.push((session, next, epoch));
            }
        } else {
            self.initial_welcome = next;
        }
        true
    }

    pub(super) async fn step_one_page(
        &mut self,
        socket: &mut MachineWriter,
        writes: &LinkWrites<'_>,
        runtime: &Runtime,
        connection: &ValidatedMachineConnection,
        offers: &mut SocketDirectMailOffers,
    ) -> Result<(), ()> {
        let mut link = MailSocket {
            socket,
            writes,
            runtime,
            connection,
            offers,
        };
        if let Some(cursor) = self.initial_welcome.take() {
            self.initial_welcome = link
                .send_welcome_backlog_bounded(
                    &mut self.retries,
                    Some(cursor),
                    None,
                    false,
                    FRESH,
                    1,
                )
                .await?;
        } else if let Some((session, cursor, epoch)) = self.moved_backlogs.pop() {
            let next = link
                .send_welcome_backlog_bounded(
                    &mut self.retries,
                    cursor,
                    Some(&session),
                    false,
                    FRESH,
                    1,
                )
                .await?;
            if next.is_some() {
                self.moved_backlogs.push((session, next, epoch));
            }
        } else if let Some(cursor) = self.deferred_direct.take() {
            self.deferred_direct = link
                .send_welcome_backlog_bounded(&mut self.retries, cursor, None, true, FRESH, 1)
                .await?
                .map(Some);
        } else {
            let overflow = if let Some((cursor, budget)) = self.overflow_scan.take() {
                Some((Some(cursor), budget))
            } else {
                self.remote_retry_ready = false;
                let now_ms = runtime.runtime().clock().now().unix_millis();
                if !self.retries.is_retry_due(now_ms) {
                    return Ok(());
                }
                self.retries.next_retry_at_ms = None;
                for (id, _) in self.retries.remote_retry_items.clone() {
                    let step = link.offer(&id).await;
                    if step == OfferStep::LinkClosed {
                        return Err(());
                    }
                    self.retries.finish_attempt(
                        &id,
                        step == OfferStep::RemoteWorkspaceUnavailable,
                        now_ms,
                    );
                }
                self.retries.take_overflow()
            };
            if let Some((cursor, budget)) = overflow {
                self.overflow_scan = link
                    .send_welcome_backlog_bounded(&mut self.retries, cursor, None, false, budget, 1)
                    .await?
                    .map(|next| (next, budget));
            }
        }
        Ok(())
    }
}
