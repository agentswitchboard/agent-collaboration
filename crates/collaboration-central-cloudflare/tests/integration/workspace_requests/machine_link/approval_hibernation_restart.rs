//! Worker Durable Object restart reconciliation for abandoned `InFlight` and
//! `SettledInFlight` approval Mac call claims.

use super::super::super::fixture::send;
use super::{Fixture, Result};
use approval_request_protocol::{
    ApprovalNoticeReply, ApprovalRequestId, DeliverEndingReply, Raise, RegisterRunReply,
};
use central_link_protocol::{
    CorrelationId, DataFrame, LinkFrame, MAX_SOCKET_MAC_CALL_ITEMS, MacCall, MacCallDeliveryKey,
    MacCallKind, MacLinkRpc, TokenRenewalResult, TypedCallResult,
    approval_rpc::{ApprovalHolderTarget, ApprovalNoticeEnvelope, ApprovalNoticeRpc},
};
use central_storage::{SqlValue, Statement};
use collaboration_central_conformance::{
    approval_link_scenarios::{
        ApprovalLinkFixture, announce_mac_calls, answer_ending, heartbeat, next_ending, raise,
        receive_frame, register_run, require_receipt,
    },
    approval_provider_scenarios::{ProviderAsk, create_bound, provider_raise},
    parent_approval_scenarios::{LedgerFixture, MacDeliveryEvent},
};
use fleet_rpc::Envelope;
use reqwest_websocket::{CloseCode, WebSocket};
use std::pin::pin;
use workspace_ids::CentralSessionId;

async fn send_frame(socket: &mut WebSocket, frame: &LinkFrame) -> Result<()> {
    let LinkFrame::Data(data) = frame else {
        return Err("expected a data frame".into());
    };
    send(socket, data).await
}

async fn renew_socket(socket: &mut WebSocket, token: String, ordinal: u16) -> Result<()> {
    let correlation_id: CorrelationId =
        format!("019f0000-0000-7000-8000-000000e6{ordinal:04x}").parse()?;
    send(
        socket,
        &DataFrame::RenewMachineToken {
            correlation_id: correlation_id.clone(),
            token: token.try_into()?,
        },
    )
    .await?;
    let LinkFrame::Data(DataFrame::MachineTokenRenewal {
        correlation_id: reply_id,
        result: TokenRenewalResult::Renewed { .. },
    }) = receive_frame(socket).await?
    else {
        return Err("expected MachineTokenRenewal::Renewed".into());
    };
    assert_eq!(reply_id, correlation_id);
    Ok(())
}

async fn assert_received_by_holder(fixture: &Fixture, request: &Raise) -> Result<()> {
    let outcome = fixture
        .read(Statement {
            sql: "SELECT delivery_state FROM approval_lifecycle_requests WHERE request_id=?",
            args: vec![SqlValue::Text(request.request_id().to_string())],
        })
        .await?;
    assert_eq!(
        outcome.rows,
        [vec![SqlValue::Text("received_by_holder".to_owned())]]
    );
    Ok(())
}

async fn persist_claim_phase(
    fixture: &Fixture,
    item: MacCallDeliveryKey,
    settled: bool,
) -> Result<()> {
    assert!(
        fixture
            .runtime()
            .control::<bool>("approval-claim-phase", &(item, settled))
            .await?
    );
    Ok(())
}

async fn open_parent_child_socket(
    fixture: &Fixture,
    capabilities: Vec<MacCallKind>,
) -> Result<(
    ApprovalHolderTarget,
    WebSocket,
    CentralSessionId,
    CentralSessionId,
)> {
    let holder = fixture.target()?;
    let mut socket = fixture.connect_without_capabilities().await?;
    if !capabilities.is_empty() {
        announce_mac_calls(&mut socket, capabilities).await?;
    }
    assert_eq!(
        register_run(&mut socket, &holder.organization_id, &holder.router_run).await?,
        RegisterRunReply::Registered {},
    );
    let (parent, parent_secret) =
        create_bound(&mut socket, &holder.organization_id, 701, None).await?;
    let (child, _) = create_bound(
        &mut socket,
        &holder.organization_id,
        702,
        Some((&parent, parent_secret)),
    )
    .await?;
    Ok((holder, socket, parent, child))
}

async fn next_notice(
    socket: &mut WebSocket,
    expected: &ApprovalRequestId,
) -> Result<(CorrelationId, ApprovalNoticeEnvelope)> {
    let LinkFrame::Data(DataFrame::CallMac {
        correlation_id,
        request,
    }) = receive_frame(socket).await?
    else {
        return Err("expected an approval notice call".into());
    };
    let MacCall::ApprovalNotice(notice) = *request else {
        return Err(format!("expected ApprovalNotice, got {request:?}").into());
    };
    assert_eq!(&notice.body.request_id, expected);
    Ok((correlation_id, notice))
}

async fn answer_notice(
    socket: &mut WebSocket,
    correlation_id: CorrelationId,
    notice: ApprovalNoticeEnvelope,
    body: ApprovalNoticeReply,
) -> Result<()> {
    let reply = ApprovalNoticeRpc::reply(Envelope {
        target: notice.target,
        body,
    });
    send_frame(
        socket,
        &LinkFrame::Data(DataFrame::MacCallReply {
            correlation_id,
            result: Box::new(TypedCallResult::Answered { reply }),
        }),
    )
    .await
}

async fn wait_without_frame(
    socket: &mut WebSocket,
    barrier: impl std::future::Future<Output = Result<()>>,
) -> Result<()> {
    use futures_util::future::{Either, select};
    match select(pin!(receive_frame(socket)), pin!(barrier)).await {
        Either::Left((frame, _)) => {
            Err(format!("unexpected frame before barrier: {:?}", frame?).into())
        }
        Either::Right((result, _)) => result,
    }
}

/// Filling `count` unread notices and renewing verifies that none were evicted;
/// any leaked pinned slot shrinks the 96-slot ledger and forces an eviction re-offer.
async fn verify_no_slot_lost(
    fixture: &Fixture,
    socket: &mut WebSocket,
    holder: &ApprovalHolderTarget,
    child: &CentralSessionId,
    count: usize,
) -> Result<()> {
    let mut completed = fixture
        .mac_event_count(MacDeliveryEvent::AfterNoticeOffer)
        .await?;
    for index in 0..count {
        let request = provider_raise(
            holder,
            child,
            900 + u16::try_from(index)?,
            ProviderAsk::Approval,
        )?;
        require_receipt(raise(socket, &holder.organization_id, request.clone()).await?)?;
        let (correlation, notice) = next_notice(socket, request.request_id()).await?;
        answer_notice(
            socket,
            correlation,
            notice,
            ApprovalNoticeReply::Received {},
        )
        .await?;
        completed += 1;
        wait_without_frame(
            socket,
            fixture.wait_mac_event_count(MacDeliveryEvent::AfterNoticeOffer, completed),
        )
        .await?;
    }
    let before_renew = fixture
        .mac_event_count(MacDeliveryEvent::BeforeNoticeOffer)
        .await?;
    renew_socket(socket, fixture.refresh().await?, 100).await?;
    heartbeat(socket).await?;
    assert_eq!(
        fixture
            .mac_event_count(MacDeliveryEvent::BeforeNoticeOffer)
            .await?,
        before_renew
    );
    assert_eq!(
        fixture
            .mac_event_count(MacDeliveryEvent::AfterNoticeOffer)
            .await?,
        completed
    );
    Ok(())
}

#[tokio::test]
async fn workerd_wake_reconciles_in_flight_ending_claim() {
    let fixture = Fixture::with_production_dispatcher()
        .await
        .expect("start Worker fixture");
    let observed: Result<()> = async {
        let (holder, mut socket, parent, child) = open_parent_child_socket(
            &fixture,
            vec![MacCallKind::ApprovalNotice, MacCallKind::DeliverEnding],
        )
        .await?;
        let request = provider_raise(&holder, &parent, 710, ProviderAsk::Approval)?;
        require_receipt(raise(&mut socket, &holder.organization_id, request.clone()).await?)?;
        let initial_after = fixture
            .mac_event_count(MacDeliveryEvent::AfterEndingOffer)
            .await?;
        fixture
            .decide_provider_approval(request.request_id())
            .await?;
        let (first, offered) = next_ending(&mut socket, &holder).await?;
        assert_eq!(offered.request_id(), request.request_id());
        // Complete the live waitUntil task while leaving the ending owed in SQLite,
        // then persist the socket attachment as InFlight before evicting the DO.
        answer_ending(
            &mut socket,
            holder.clone(),
            first.clone(),
            DeliverEndingReply::StopOwed {},
        )
        .await?;
        wait_without_frame(
            &mut socket,
            fixture.wait_mac_event_count(MacDeliveryEvent::AfterEndingOffer, initial_after + 1),
        )
        .await?;
        persist_claim_phase(
            &fixture,
            MacCallDeliveryKey::Ending(request.request_id().clone(), holder.router_run.clone()),
            false,
        )
        .await?;

        fixture.hibernate_ledger_socket().await?;
        let before_offers = fixture
            .mac_event_count(MacDeliveryEvent::BeforeEndingOffer)
            .await?;
        let after_offers = fixture
            .mac_event_count(MacDeliveryEvent::AfterEndingOffer)
            .await?;

        // Wake the cold DO with the Mac's late reply to the first call (not a renewal).
        answer_ending(
            &mut socket,
            holder.clone(),
            first.clone(),
            DeliverEndingReply::Received {},
        )
        .await?;
        let (second, retried) = next_ending(&mut socket, &holder).await?;
        assert_ne!(second, first);
        assert_eq!(retried, offered);
        answer_ending(
            &mut socket,
            holder.clone(),
            second,
            DeliverEndingReply::Received {},
        )
        .await?;
        wait_without_frame(
            &mut socket,
            fixture.wait_mac_event_count(MacDeliveryEvent::AfterEndingOffer, after_offers + 1),
        )
        .await?;
        assert_received_by_holder(&fixture, &request).await?;
        // A renewal comes only after the wake-up re-offer has been checked and accepted.
        renew_socket(&mut socket, fixture.refresh().await?, 2).await?;
        heartbeat(&mut socket).await?;
        assert_eq!(
            fixture
                .mac_event_count(MacDeliveryEvent::BeforeEndingOffer)
                .await?,
            before_offers + 1
        );
        assert_eq!(
            fixture
                .mac_event_count(MacDeliveryEvent::AfterEndingOffer)
                .await?,
            after_offers + 1
        );

        verify_no_slot_lost(
            &fixture,
            &mut socket,
            &holder,
            &child,
            MAX_SOCKET_MAC_CALL_ITEMS,
        )
        .await?;
        socket.close(CloseCode::Normal, None).await?;
        Ok(())
    }
    .await;
    fixture.close().await.expect("close Worker fixture");
    observed.expect("Worker scenario");
}

#[tokio::test]
async fn workerd_wake_reconciles_in_flight_notice_claim() {
    let fixture = Fixture::with_production_dispatcher()
        .await
        .expect("start Worker fixture");
    let observed: Result<()> = async {
        let (holder, mut socket, parent, child) = open_parent_child_socket(
            &fixture,
            vec![MacCallKind::ApprovalNotice, MacCallKind::DeliverEnding],
        )
        .await?;
        let initial_after = fixture
            .mac_event_count(MacDeliveryEvent::AfterNoticeOffer)
            .await?;
        let request = provider_raise(&holder, &child, 720, ProviderAsk::Approval)?;
        let missed_initial = fixture.missed_offer_log_count(request.request_id())?;
        require_receipt(raise(&mut socket, &holder.organization_id, request.clone()).await?)?;
        let (first, notice) = next_notice(&mut socket, request.request_id()).await?;
        answer_notice(
            &mut socket,
            first.clone(),
            notice.clone(),
            ApprovalNoticeReply::NotHere {},
        )
        .await?;
        wait_without_frame(
            &mut socket,
            fixture.wait_mac_event_count(MacDeliveryEvent::AfterNoticeOffer, initial_after + 1),
        )
        .await?;
        fixture
            .wait_missed_offer_log_count(request.request_id(), missed_initial + 1)
            .await?;
        assert_eq!(
            fixture.missed_offer_log_count(request.request_id())?,
            missed_initial + 1,
            "NotHere reply on Worker must log exactly one missed-offer line for {}",
            request.request_id()
        );
        persist_claim_phase(
            &fixture,
            MacCallDeliveryKey::Notice(request.request_id().clone(), parent.clone()),
            false,
        )
        .await?;

        fixture.hibernate_ledger_socket().await?;
        let before_offers = fixture
            .mac_event_count(MacDeliveryEvent::BeforeNoticeOffer)
            .await?;
        let after_offers = fixture
            .mac_event_count(MacDeliveryEvent::AfterNoticeOffer)
            .await?;

        renew_socket(&mut socket, fixture.refresh().await?, 3).await?;
        let (second, retried) = next_notice(&mut socket, request.request_id()).await?;
        assert_ne!(second, first);
        assert_eq!(retried.target, notice.target);
        answer_notice(
            &mut socket,
            second,
            retried,
            ApprovalNoticeReply::Received {},
        )
        .await?;
        wait_without_frame(
            &mut socket,
            fixture.wait_mac_event_count(MacDeliveryEvent::AfterNoticeOffer, after_offers + 1),
        )
        .await?;
        renew_socket(&mut socket, fixture.refresh().await?, 4).await?;
        heartbeat(&mut socket).await?;
        assert_eq!(
            fixture
                .mac_event_count(MacDeliveryEvent::BeforeNoticeOffer)
                .await?,
            before_offers + 1
        );
        assert_eq!(
            fixture
                .mac_event_count(MacDeliveryEvent::AfterNoticeOffer)
                .await?,
            after_offers + 1
        );

        // One unread Done notice is in slot 0; 95 more fill all 96 slots if none leaked.
        verify_no_slot_lost(
            &fixture,
            &mut socket,
            &holder,
            &child,
            MAX_SOCKET_MAC_CALL_ITEMS - 1,
        )
        .await?;
        socket.close(CloseCode::Normal, None).await?;
        Ok(())
    }
    .await;
    fixture.close().await.expect("close Worker fixture");
    observed.expect("Worker scenario");
}

#[tokio::test]
async fn workerd_wake_reconciles_settled_in_flight_ending_claim() {
    let fixture = Fixture::with_production_dispatcher()
        .await
        .expect("start Worker fixture");
    let observed: Result<()> = async {
        let (holder, mut socket, parent, child) = open_parent_child_socket(
            &fixture,
            vec![MacCallKind::ApprovalNotice, MacCallKind::DeliverEnding],
        )
        .await?;
        let request = provider_raise(&holder, &parent, 730, ProviderAsk::Approval)?;
        require_receipt(raise(&mut socket, &holder.organization_id, request.clone()).await?)?;
        let initial_after = fixture
            .mac_event_count(MacDeliveryEvent::AfterEndingOffer)
            .await?;
        fixture
            .decide_provider_approval(request.request_id())
            .await?;
        let (first, offered) = next_ending(&mut socket, &holder).await?;
        assert_eq!(offered.request_id(), request.request_id());
        answer_ending(
            &mut socket,
            holder.clone(),
            first,
            DeliverEndingReply::Received {},
        )
        .await?;
        wait_without_frame(
            &mut socket,
            fixture.wait_mac_event_count(MacDeliveryEvent::AfterEndingOffer, initial_after + 1),
        )
        .await?;
        assert_received_by_holder(&fixture, &request).await?;
        // Persist SettledInFlight (settled in SQLite, slot not yet freed) before eviction.
        persist_claim_phase(
            &fixture,
            MacCallDeliveryKey::Ending(request.request_id().clone(), holder.router_run.clone()),
            true,
        )
        .await?;

        fixture.hibernate_ledger_socket().await?;
        let before_offers = fixture
            .mac_event_count(MacDeliveryEvent::BeforeEndingOffer)
            .await?;
        let after_offers = fixture
            .mac_event_count(MacDeliveryEvent::AfterEndingOffer)
            .await?;

        renew_socket(&mut socket, fixture.refresh().await?, 5).await?;
        heartbeat(&mut socket).await?;
        assert_eq!(
            fixture
                .mac_event_count(MacDeliveryEvent::BeforeEndingOffer)
                .await?,
            before_offers
        );
        assert_eq!(
            fixture
                .mac_event_count(MacDeliveryEvent::AfterEndingOffer)
                .await?,
            after_offers
        );

        verify_no_slot_lost(
            &fixture,
            &mut socket,
            &holder,
            &child,
            MAX_SOCKET_MAC_CALL_ITEMS,
        )
        .await?;
        socket.close(CloseCode::Normal, None).await?;
        Ok(())
    }
    .await;
    fixture.close().await.expect("close Worker fixture");
    observed.expect("Worker scenario");
}

#[tokio::test]
async fn workerd_wake_drops_expired_in_flight_notice_claim() {
    let fixture = Fixture::with_production_dispatcher()
        .await
        .expect("start Worker fixture");
    let observed: Result<()> = async {
        let (holder, mut socket, parent, child) =
            open_parent_child_socket(&fixture, vec![]).await?;
        let request = provider_raise(&holder, &child, 740, ProviderAsk::Approval)?;
        require_receipt(raise(&mut socket, &holder.organization_id, request.clone()).await?)?;
        for step in 0..7_u16 {
            fixture.advance(500).await?;
            renew_socket(&mut socket, fixture.refresh().await?, 20 + step).await?;
        }
        fixture.advance(100).await?;
        announce_mac_calls(&mut socket, vec![MacCallKind::ApprovalNotice]).await?;
        heartbeat(&mut socket).await?;
        persist_claim_phase(
            &fixture,
            MacCallDeliveryKey::Notice(request.request_id().clone(), parent),
            false,
        )
        .await?;

        fixture.hibernate_ledger_socket().await?;
        let before_offers = fixture
            .mac_event_count(MacDeliveryEvent::BeforeNoticeOffer)
            .await?;
        let after_offers = fixture
            .mac_event_count(MacDeliveryEvent::AfterNoticeOffer)
            .await?;

        renew_socket(&mut socket, fixture.refresh().await?, 30).await?;
        heartbeat(&mut socket).await?;
        assert_eq!(
            fixture
                .mac_event_count(MacDeliveryEvent::BeforeNoticeOffer)
                .await?,
            before_offers
        );
        assert_eq!(
            fixture
                .mac_event_count(MacDeliveryEvent::AfterNoticeOffer)
                .await?,
            after_offers
        );

        verify_no_slot_lost(
            &fixture,
            &mut socket,
            &holder,
            &child,
            MAX_SOCKET_MAC_CALL_ITEMS,
        )
        .await?;
        socket.close(CloseCode::Normal, None).await?;
        Ok(())
    }
    .await;
    fixture.close().await.expect("close Worker fixture");
    observed.expect("Worker scenario");
}
