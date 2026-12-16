//! Hibernation-safe continuation of mail scans on one physical socket.
use super::{
    OrgRuntime,
    workspace_machine_link_io::{OfferStep, WelcomeMailPump},
    workspace_socket_attachment::{
        SocketAttachment, mutate_pending_mail_drains as update, socket_open, socket_tag,
    },
};
use fleet_contracts::mail_link::{
    REMOTE_WORKSPACE_RETRY_ATTEMPTS, WELCOME_ASYNC_CHUNK_STEPS, WELCOME_MAX_SYNC_STEPS,
    WelcomeRawCursor, WelcomeScanOutcome,
};
use std::sync::Arc;
use worker::{Result, WebSocket, send::SendFuture};
use workspace_ids::CentralSessionId;
use workspace_model::central_mail::MessageBody;

type Cursor = Option<WelcomeRawCursor>;
const FRESH: Option<u8> = Some(REMOTE_WORKSPACE_RETRY_ATTEMPTS);

enum ScanScope<'a> {
    All,
    Direct,
    Session(&'a CentralSessionId),
}

impl WelcomeMailPump {
    async fn chunk(
        &self,
        runtime: &OrgRuntime,
        socket: &WebSocket,
        mut cursor: Cursor,
        scope: ScanScope<'_>,
        budget: Option<u8>,
        steps: usize,
    ) -> Result<Cursor> {
        let session = match scope {
            ScanScope::Session(session) => Some(session),
            _ => None,
        };
        for _ in 0..steps {
            if !socket_open(socket) {
                return Ok(None);
            }
            let Some(record) = SocketAttachment::read(socket)? else {
                self.close_machine_link(socket, 1008, Some("connection identity missing"))?;
                return Ok(None);
            };
            let page = match runtime
                .windowed_welcome_scan_page_in_held_turn(
                    &record.authority,
                    cursor.as_ref(),
                    session,
                    matches!(scope, ScanScope::Direct),
                )
                .await
            {
                Ok(WelcomeScanOutcome::Ready(page)) => page,
                Ok(WelcomeScanOutcome::AuthorityLapsed(cause)) => {
                    self.close_machine_link(socket, cause.code(), None)?;
                    return Ok(None);
                }
                Err(failure) => {
                    worker::console_warn!("central could not read mail backlog: {failure}");
                    self.close_machine_link(socket, 1011, Some("central unavailable"))?;
                    return Ok(None);
                }
            };
            if !page.remote_unavailable_ids.is_empty() && budget.is_some() {
                update(socket, None, |d| {
                    d.retries.record_scan(
                        &page,
                        cursor.as_ref(),
                        budget,
                        runtime.runtime().clock().now().unix_millis(),
                    )
                })?;
            }
            for row in page.deliveries {
                let id = &row.message.message_id;
                if matches!(row.message.body, MessageBody::Direct { .. })
                    && SocketAttachment::read(socket)?.is_some_and(|a| {
                        a.mail_offers.has_deferred() && !a.mail_offers.is_claimed(id)
                    })
                {
                    continue;
                }
                if self
                    .offer_windowed_mail(runtime, socket, id, budget, cursor.as_ref())
                    .await?
                    == OfferStep::LinkClosed
                {
                    return Ok(None);
                }
            }
            cursor = page.next_cursor;
            if page.exhausted {
                return Ok(None);
            }
        }
        Ok(cursor)
    }

    pub(super) async fn start_initial(
        &self,
        runtime: &OrgRuntime,
        socket: &WebSocket,
    ) -> Result<()> {
        let next = self
            .chunk(
                runtime,
                socket,
                None,
                ScanScope::All,
                FRESH,
                WELCOME_MAX_SYNC_STEPS,
            )
            .await?;
        if next.is_some() {
            update(socket, None, |d| d.initial_welcome = next)?;
        }
        Ok(())
    }

    pub(super) async fn start_moved(
        &self,
        runtime: &OrgRuntime,
        socket: &WebSocket,
        session: &CentralSessionId,
    ) -> Result<()> {
        let mut next = self
            .chunk(
                runtime,
                socket,
                None,
                ScanScope::Session(session),
                FRESH,
                WELCOME_MAX_SYNC_STEPS,
            )
            .await?;
        if !socket_open(socket) {
            return Ok(());
        }
        let queued = update(socket, None, |d| {
            d.enqueue_moved_backlog(session, &mut next)
        })?;
        while !queued && next.is_some() {
            next = self
                .chunk(
                    runtime,
                    socket,
                    next,
                    ScanScope::Session(session),
                    FRESH,
                    WELCOME_ASYNC_CHUNK_STEPS,
                )
                .await?;
        }
        Ok(())
    }

    pub(super) async fn start_deferred(
        &self,
        runtime: &OrgRuntime,
        socket: &WebSocket,
    ) -> Result<()> {
        let Some(a) = SocketAttachment::read(socket)? else {
            return Ok(());
        };
        let d = a.pending_mail_drains;
        self.deferred(
            runtime,
            socket,
            d.deferred_direct_cursor,
            d.deferred_direct_epoch,
            WELCOME_MAX_SYNC_STEPS,
        )
        .await
    }

    async fn deferred(
        &self,
        runtime: &OrgRuntime,
        socket: &WebSocket,
        cursor: Cursor,
        epoch: u64,
        steps: usize,
    ) -> Result<()> {
        let next = self
            .chunk(runtime, socket, cursor, ScanScope::Direct, FRESH, steps)
            .await?;
        update(socket, None, |d| {
            if d.deferred_direct_epoch == epoch {
                d.deferred_direct_active = next.is_some();
                d.deferred_direct_cursor = next;
            }
        })
    }

    pub(super) fn ensure_pump_running(
        &self,
        runtime: &Arc<OrgRuntime>,
        socket: &WebSocket,
        retry: bool,
    ) -> Result<()> {
        let Some(tag) = socket_tag(&self.state, socket) else {
            return Ok(());
        };
        let now_ms = runtime.runtime().clock().now().unix_millis();
        if !socket_open(socket)
            || !SocketAttachment::read(socket)?.is_some_and(|a| {
                let d = a.pending_mail_drains;
                d.has_active_drains() || (retry && d.retries.is_retry_due(now_ms))
            })
        {
            return Ok(());
        }
        let Some(guard) = self.mail_offers.begin_pump(tag) else {
            return Ok(());
        };
        let runtime = runtime.clone();
        let connection = socket.clone();
        let pump = self.clone();
        self.pending_mac_calls.run_socket_completion(
            &self.state,
            socket,
            Box::pin(SendFuture::new(async move {
                let _guard = guard;
                if let Err(error) = pump.run(&runtime, &connection, retry).await {
                    worker::console_warn!("mail continuation failed: {error}");
                    let _ = pump.close_machine_link(&connection, 1011, Some("central unavailable"));
                }
            })),
        );
        Ok(())
    }

    async fn run(&self, runtime: &OrgRuntime, socket: &WebSocket, mut retry: bool) -> Result<()> {
        while socket_open(socket) {
            let Some(record) = SocketAttachment::read(socket)? else {
                break;
            };
            let drains = record.pending_mail_drains;
            let now_ms = runtime.runtime().clock().now().unix_millis();
            if let Some(cursor) = drains.initial_welcome {
                let next = self
                    .chunk(
                        runtime,
                        socket,
                        Some(cursor),
                        ScanScope::All,
                        FRESH,
                        WELCOME_ASYNC_CHUNK_STEPS,
                    )
                    .await?;
                #[cfg(feature = "test-support")]
                runtime
                    .runtime()
                    .pause_points()
                    .reached_engine(
                        fleet_runtime::PausePoint::AfterMachineMailOffer,
                        "initial-welcome-chunk",
                    )
                    .await;
                update(socket, None, |d| d.initial_welcome = next)?;
            } else if let Some((session, cursor, epoch)) = drains.moved_backlogs.into_iter().next()
            {
                let next = self
                    .chunk(
                        runtime,
                        socket,
                        cursor,
                        ScanScope::Session(&session),
                        FRESH,
                        WELCOME_ASYNC_CHUNK_STEPS,
                    )
                    .await?;
                update(socket, None, |d| {
                    d.moved_backlogs.retain_mut(|(key, progress, version)| {
                        if key == &session && *version == epoch {
                            *progress = next.clone();
                            return progress.is_some();
                        }
                        true
                    });
                })?;
            } else if drains.deferred_direct_active {
                self.deferred(
                    runtime,
                    socket,
                    drains.deferred_direct_cursor,
                    drains.deferred_direct_epoch,
                    WELCOME_ASYNC_CHUNK_STEPS,
                )
                .await?;
            } else if std::mem::take(&mut retry) && drains.retries.is_retry_due(now_ms) {
                update(socket, None, |d| d.retries.next_retry_at_ms = None)?;
                for (id, _) in drains.retries.remote_retry_items {
                    let step = self
                        .offer_windowed_mail(runtime, socket, &id, None, None)
                        .await?;
                    if step == OfferStep::LinkClosed {
                        return Ok(());
                    }
                    update(socket, None, |d| {
                        d.retries.finish_attempt(
                            &id,
                            step == OfferStep::RemoteWorkspaceUnavailable,
                            now_ms,
                        )
                    })?;
                }
                if let Some((mut cursor, budget)) =
                    update(socket, None, |d| d.retries.take_overflow())?
                {
                    loop {
                        cursor = self
                            .chunk(
                                runtime,
                                socket,
                                cursor,
                                ScanScope::All,
                                budget,
                                WELCOME_ASYNC_CHUNK_STEPS,
                            )
                            .await?;
                        if cursor.is_none() {
                            break;
                        }
                    }
                }
            } else {
                break;
            }
        }
        Ok(())
    }
}
