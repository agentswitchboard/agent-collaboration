//! Full 96-slot Mac call ledger eviction and recovery across hibernation and renewal.

use super::{
    ApprovalRequestId, CorrelationId, DataFrame, LinkFrame, MacCall, Result, WebSocket,
    answer_notice, commit_parent_read, first_read, heartbeat, next_notice, parent_and_child,
    register, wait_without_frame,
};
use crate::{
    approval_link_scenarios::{
        announce_mac_calls, answer_ending, ending_frame, exchange_registered_mail,
        observe_received, raise, receive_frame, register_mail_sender, renew_with_reader,
        require_receipt,
    },
    approval_provider_scenarios::{ProviderAsk, provider_raise},
    parent_approval_scenarios::{LedgerFixture, MacDeliveryEvent},
};
use approval_request_protocol::{DeliverEndingReply, Raise};
use central_link_protocol::{
    MAX_SOCKET_MAC_CALL_ITEMS, MacCallKind, approval_rpc::ApprovalNoticeEnvelope,
};
use central_storage::SqlValue;
use futures_util::future::{Either, select};
use reqwest_websocket::CloseCode;
use std::{
    collections::{BTreeSet, VecDeque},
    future::Future,
    pin::pin,
};

struct EvictedNoticeTracker {
    parent: workspace_ids::CentralSessionId,
    all_unread: Vec<Raise>,
    in_ledger: VecDeque<ApprovalRequestId>,
    pre_renewal_reoffered: BTreeSet<ApprovalRequestId>,
    max_pre_renewal_reoffers: usize,
}

impl EvictedNoticeTracker {
    fn new(parent: workspace_ids::CentralSessionId, max_pre_renewal_reoffers: usize) -> Self {
        Self {
            parent,
            all_unread: Vec::new(),
            in_ledger: VecDeque::new(),
            pre_renewal_reoffered: BTreeSet::new(),
            max_pre_renewal_reoffers,
        }
    }

    fn record_new(&mut self, request: Raise) {
        self.push_ledger(request.request_id().clone());
        self.all_unread.push(request);
    }

    fn push_ledger(&mut self, id: ApprovalRequestId) {
        if self.in_ledger.len() >= MAX_SOCKET_MAC_CALL_ITEMS {
            self.in_ledger.pop_front();
        }
        self.in_ledger.push_back(id);
    }

    fn record_ending_reclaimed(&mut self) {
        if self.in_ledger.len() >= MAX_SOCKET_MAC_CALL_ITEMS {
            self.in_ledger.pop_front();
        }
    }

    fn evicted(&self) -> Vec<&Raise> {
        self.all_unread
            .iter()
            .filter(|request| !self.in_ledger.contains(request.request_id()))
            .collect()
    }

    async fn accept_reoffer(
        &mut self,
        socket: &mut WebSocket,
        correlation_id: CorrelationId,
        notice: ApprovalNoticeEnvelope,
    ) -> Result<()> {
        if notice.target.session_id != self.parent {
            return Err("re-offered notice targeted another parent session".into());
        }
        let id = notice.body.request_id.clone();
        if !self
            .evicted()
            .iter()
            .any(|request| request.request_id() == &id)
        {
            return Err(format!("non-evicted notice arrived before renewal: {id}").into());
        }
        if self.pre_renewal_reoffered.len() >= self.max_pre_renewal_reoffers {
            return Err(format!(
                "expected at most {} early re-offers before renewal, got extra notice {id}",
                self.max_pre_renewal_reoffers
            )
            .into());
        }
        if !self.pre_renewal_reoffered.insert(id.clone()) {
            return Err(format!("duplicate re-offered notice before renewal: {id}").into());
        }
        answer_notice(socket, correlation_id, notice).await?;
        self.push_ledger(id);
        Ok(())
    }

    async fn wait_barrier(
        &mut self,
        socket: &mut WebSocket,
        barrier: impl Future<Output = Result<()>>,
    ) -> Result<()> {
        tokio::pin!(barrier);
        loop {
            let frame = match select(pin!(receive_frame(socket)), barrier.as_mut()).await {
                Either::Right((result, _)) => return result,
                Either::Left((frame, _)) => frame?,
            };
            let LinkFrame::Data(DataFrame::CallMac {
                correlation_id,
                request,
            }) = frame
            else {
                return Err(
                    format!("unexpected frame before the delivery barrier: {frame:?}").into(),
                );
            };
            let MacCall::ApprovalNotice(notice) = *request else {
                return Err(format!(
                    "unexpected Mac call before the delivery barrier: {request:?}"
                )
                .into());
            };
            self.accept_reoffer(socket, correlation_id, notice).await?;
        }
    }

    async fn next_non_notice(&mut self, socket: &mut WebSocket) -> Result<LinkFrame> {
        loop {
            let frame = receive_frame(socket).await?;
            match frame {
                LinkFrame::Data(DataFrame::CallMac {
                    correlation_id,
                    request,
                }) if matches!(*request, MacCall::ApprovalNotice(_)) => {
                    let MacCall::ApprovalNotice(notice) = *request else {
                        return Err("expected a parent notice".into());
                    };
                    self.accept_reoffer(socket, correlation_id, notice).await?;
                }
                other => return Ok(other),
            }
        }
    }
}

pub async fn full_mac_call_ledger_recovers_on_committed_read(
    fixture: &impl LedgerFixture,
) -> Result<()> {
    let holder = fixture.target()?;
    let mut socket = fixture.connect_without_capabilities().await?;
    announce_mac_calls(
        &mut socket,
        vec![MacCallKind::ApprovalNotice, MacCallKind::DeliverEnding],
    )
    .await?;
    register(&mut socket, &holder).await?;
    let (parent, child) = parent_and_child(&mut socket, &holder, 101).await?;
    let max_pre_renewal_reoffers = usize::from(fixture.hibernates_ledger_socket());
    let mut tracker =
        EvictedNoticeTracker::new(parent.session_id.clone(), max_pre_renewal_reoffers);
    for index in 0..MAX_SOCKET_MAC_CALL_ITEMS {
        let request = provider_raise(
            &holder,
            &child,
            200 + u16::try_from(index)?,
            ProviderAsk::Approval,
        )?;
        require_receipt(raise(&mut socket, &holder.organization_id, request.clone()).await?)?;
        let (correlation, notice) = next_notice(&mut socket, request.request_id()).await?;
        answer_notice(&mut socket, correlation, notice).await?;
        wait_without_frame(
            &mut socket,
            fixture.wait_mac_event_count(
                MacDeliveryEvent::AfterNoticeOffer,
                u64::try_from(index)? + 1,
            ),
        )
        .await?;
        tracker.record_new(request);
    }
    let mail_sender = register_mail_sender(fixture, &mut socket, &holder.machine_id, 61).await?;
    fixture.hibernate_ledger_socket().await?;
    let previous_offers = fixture
        .mac_event_count(MacDeliveryEvent::AfterNoticeOffer)
        .await?;
    let extra = provider_raise(&holder, &child, 400, ProviderAsk::Approval)?;
    require_receipt(raise(&mut socket, &holder.organization_id, extra.clone()).await?)?;
    let (correlation, notice) = next_notice(&mut socket, extra.request_id()).await?;
    answer_notice(&mut socket, correlation, notice).await?;
    tracker.record_new(extra.clone());
    tracker
        .wait_barrier(
            &mut socket,
            fixture.wait_mac_event_count(MacDeliveryEvent::AfterNoticeOffer, previous_offers + 1),
        )
        .await?;
    if !tracker.pre_renewal_reoffered.is_empty() {
        let expected_offers =
            previous_offers + 1 + u64::try_from(tracker.pre_renewal_reoffered.len())?;
        wait_without_frame(
            &mut socket,
            fixture.wait_mac_event_count(MacDeliveryEvent::AfterNoticeOffer, expected_offers),
        )
        .await?;
    }
    if first_read(fixture, &parent.session_id, extra.request_id()).await? != [[SqlValue::Null]] {
        return Err("extra notice was unexpectedly marked read".into());
    }
    exchange_registered_mail(fixture, &mut socket, mail_sender, async |link| {
        tracker.next_non_notice(link).await
    })
    .await?;

    // A request from the parent itself consumes no additional parent notice.
    let ending = provider_raise(&holder, &parent.session_id, 401, ProviderAsk::Approval)?;
    require_receipt(raise(&mut socket, &holder.organization_id, ending.clone()).await?)?;
    fixture
        .decide_provider_approval(ending.request_id())
        .await?;
    let (correlation, offered) =
        ending_frame(tracker.next_non_notice(&mut socket).await?, &holder)?;
    if offered.request_id() != ending.request_id() {
        return Err("ending offer named another request".into());
    }
    answer_ending(
        &mut socket,
        holder.clone(),
        correlation,
        DeliverEndingReply::Received {},
    )
    .await?;
    observe_received(fixture, &ending).await?;
    tracker.record_ending_reclaimed();
    heartbeat(&mut socket).await?;

    let early_reoffers = tracker.pre_renewal_reoffered.len();
    if fixture.hibernates_ledger_socket() {
        if early_reoffers > 1 {
            return Err(format!(
                "expected at most 1 early re-offer on Worker before renewal, got {early_reoffers}"
            )
            .into());
        }
    } else if early_reoffers != 0 {
        return Err(format!(
            "expected 0 early re-offers on self-hosted Central before renewal, got {early_reoffers}"
        )
        .into());
    }
    let mut remaining: Vec<Raise> = tracker.evicted().into_iter().cloned().collect();
    if remaining.len() != 2 {
        return Err(format!(
            "expected 2 evicted notices before renewal, got {}",
            remaining.len()
        )
        .into());
    }
    let evicted = remaining
        .first()
        .ok_or("no evicted request remained")?
        .clone();
    if first_read(fixture, &parent.session_id, evicted.request_id()).await? != [[SqlValue::Null]] {
        return Err("evicted notice was unexpectedly marked read".into());
    }
    renew_with_reader(&mut socket, fixture.refresh().await?, async |link| {
        tracker.next_non_notice(link).await
    })
    .await?;
    remaining = tracker.evicted().into_iter().cloned().collect();
    if remaining.is_empty() {
        return Err("expected evicted notices to remain for renewal recovery".into());
    }
    while !remaining.is_empty() {
        let LinkFrame::Data(DataFrame::CallMac {
            correlation_id,
            request,
        }) = receive_frame(&mut socket).await?
        else {
            return Err("expected a recovered notice frame".into());
        };
        let MacCall::ApprovalNotice(notice) = *request else {
            return Err("expected a parent notice".into());
        };
        if notice.target.session_id != parent.session_id {
            return Err("recovered notice targeted another parent session".into());
        }
        let position = remaining
            .iter()
            .position(|expected| expected.request_id() == &notice.body.request_id)
            .ok_or_else(|| {
                format!(
                    "unexpected or duplicate recovered notice: {}",
                    notice.body.request_id
                )
            })?;
        remaining.remove(position);
        answer_notice(&mut socket, correlation_id, notice).await?;
    }
    commit_parent_read(&mut socket, &holder, &parent, &evicted).await?;
    heartbeat(&mut socket).await?;
    socket.close(CloseCode::Normal, None).await?;
    Ok(())
}
