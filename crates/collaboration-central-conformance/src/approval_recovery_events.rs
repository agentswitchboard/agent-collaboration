//! Reconciliation and repeated recovery on the original physical connection.
use super::{
    CloseCode, DeliverEndingReply, DeliveryGoal, EndingReader, LedgerFixture, MacCallKind,
    MacDeliveryEvent, ProviderAsk, Result, SqlValue, Statement, WaitingHolder, WebSocket,
    announce_mac_calls, answer_ending, create_bound, heartbeat, next_ending, observe_received,
    provider_raise, raise, receive_frame, register, renew, renew_holder, require_receipt,
    wait_without_frame,
};
/// A failed save must reconcile the same answer, without asking the Mac twice.
pub async fn reply_save_rollback(fixture: &impl LedgerFixture) -> Result<()> {
    reply_save_fault(
        fixture,
        async || fixture.fail_next_applying_write().await,
        || Ok(()),
    )
    .await
}

pub async fn reply_save_fault(
    fixture: &impl LedgerFixture,
    arm: impl AsyncFnOnce() -> Result<()>,
    verify: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let mut holder = WaitingHolder::open(fixture).await?;
    fixture
        .decide_provider_approval(holder.ending.request.request_id())
        .await?;
    let frame = receive_frame(&mut holder.socket).await?;
    arm().await?;
    holder.ending.accept(&mut holder.socket, frame).await?;
    holder
        .require_delivery(fixture, DeliveryGoal::FirstAttempt, async || verify())
        .await
}

/// Hibernation preserves the open socket but loses the live round owner.
pub async fn hibernate_between_ending_offers(fixture: &impl LedgerFixture) -> Result<()> {
    let mut holder = WaitingHolder::open(fixture).await?;
    fixture
        .decide_provider_approval(holder.ending.request.request_id())
        .await?;
    let target = holder.ending.target.clone();
    let (first, request) = next_ending(&mut holder.socket, &target).await?;
    holder.ending.check(request)?;
    answer_ending(
        &mut holder.socket,
        target,
        first.clone(),
        DeliverEndingReply::StopOwed {},
    )
    .await?;
    let completed = MacDeliveryEvent::AfterEndingOffer;
    wait_without_frame(
        &mut holder.socket,
        fixture.wait_mac_event_count(completed, holder.first_completion),
    )
    .await?;
    crate::approval_link_scenarios::require_owed(fixture, &holder.ending.request).await?;
    fixture.hibernate_ledger_socket().await?;
    holder.ending.unanswered = Some(first);
    holder.first_completion = fixture.mac_event_count(completed).await? + 1;
    renew(&mut holder.socket, fixture.refresh().await?).await?;
    holder.require_first_delivery(fixture).await
}

/// Five consecutive events miss all ten endings. Even the tenth must
/// arrive at each event before the first retry gets the socket.
pub async fn missed_through_five_events(fixture: &impl LedgerFixture) -> Result<()> {
    use std::collections::BTreeSet;
    let target = fixture.target()?;
    let mut socket = fixture.connect_without_capabilities().await?;
    register(&mut socket, &target).await?;
    let (session, _) = create_bound(&mut socket, &target.organization_id, 102, None).await?;
    let completed = MacDeliveryEvent::AfterEndingOffer;
    let mut expected = fixture.mac_event_count(completed).await?;
    let mut requests = Vec::new();
    for index in 0..10_u16 {
        let request = provider_raise(&target, &session, 600 + index, ProviderAsk::Approval)?;
        require_receipt(raise(&mut socket, &target.organization_id, request.clone()).await?)?;
        fixture.decide_distinct(request.request_id(), index).await?;
        requests.push(request);
    }
    expected += 10;
    wait_without_frame(
        &mut socket,
        fixture.wait_mac_event_count(completed, expected),
    )
    .await?;
    announce_mac_calls(&mut socket, vec![MacCallKind::DeliverEnding]).await?;
    let mut correlations = BTreeSet::new();
    for event in 1..=6 {
        if event > 1 {
            fixture.advance(60).await?;
            renew(&mut socket, fixture.refresh().await?).await?;
        }
        let accepted = event == 6;
        for wave in 0..if accepted { 1 } else { 2 } {
            if wave == 1 {
                fixture.advance(1).await?;
            }
            let mut seen = BTreeSet::new();
            for _ in 0..10 {
                let (id, offered) = next_ending(&mut socket, &target).await?;
                assert!(correlations.insert(String::from(id.clone())));
                let original = requests
                    .iter()
                    .find(|r| r.request_id() == offered.request_id())
                    .ok_or("unknown ending")?;
                assert!(
                    seen.insert(original.request_id().clone()),
                    "duplicate in event {event}, wave {wave}"
                );
                assert_eq!(offered.contents_digest(), &original.contents_digest()?);
                let answer = if accepted {
                    DeliverEndingReply::Received {}
                } else {
                    DeliverEndingReply::HolderNotReady {}
                };
                answer_ending(&mut socket, target.clone(), id, answer).await?;
            }
            expected += 10;
            wait_without_frame(
                &mut socket,
                fixture.wait_mac_event_count(completed, expected),
            )
            .await?;
        }
        for request in &requests {
            if accepted {
                observe_received(fixture, request).await?;
            } else {
                crate::approval_link_scenarios::require_owed(fixture, request).await?;
            }
        }
        heartbeat(&mut socket).await?;
    }
    socket.close(CloseCode::Normal, None).await?;
    Ok(())
}

pub async fn renewal_during_only_offer(fixture: &impl LedgerFixture) -> Result<()> {
    let mut holder = WaitingHolder::open(fixture).await?;
    let target = holder.ending.target.clone();
    fixture
        .decide_provider_approval(holder.ending.request.request_id())
        .await?;
    let (first, request) = next_ending(&mut holder.socket, &target).await?;
    holder.ending.check(request.clone())?;
    for _ in 0..2 {
        renew(&mut holder.socket, fixture.refresh().await?).await?;
    }
    answer_ending(
        &mut holder.socket,
        target.clone(),
        first.clone(),
        DeliverEndingReply::StopOwed {},
    )
    .await?;
    let (next, retried) = next_ending(&mut holder.socket, &target).await?;
    assert_ne!(first, next);
    assert_eq!(request, retried);
    answer_ending(
        &mut holder.socket,
        target,
        next,
        DeliverEndingReply::Received {},
    )
    .await?;
    wait_without_frame(
        &mut holder.socket,
        fixture.wait_mac_event_count(
            MacDeliveryEvent::AfterEndingOffer,
            holder.first_completion + 1,
        ),
    )
    .await?;
    observe_received(fixture, &holder.ending.request).await?;
    heartbeat(&mut holder.socket).await?;
    holder.socket.close(CloseCode::Normal, None).await?;
    Ok(())
}

/// Hold a real workspace drain in another workspace until both decisions have
/// receipts. The second live offer pauses before claiming the socket, so only
/// renewal can deliver it. Releasing its competitor must not produce a duplicate.
pub async fn approvals_during_blocked_drain(
    fixture: &impl LedgerFixture,
    socket: &mut WebSocket,
    workspace: &workspace_ids::WorkspaceId,
    finish_drain: impl AsyncFnOnce() -> Result<()>,
) -> Result<()> {
    let target = fixture.target()?;
    let recovery = MacDeliveryEvent::EndingRecoveryFinished;
    let prior = fixture.mac_event_count(recovery).await?;
    announce_mac_calls(socket, vec![MacCallKind::DeliverEnding]).await?;
    register(socket, &target).await?;
    wait_without_frame(socket, fixture.wait_mac_event_count(recovery, prior + 1)).await?;
    let (session, _) = create_bound(socket, &target.organization_id, 103, None).await?;
    let after = MacDeliveryEvent::AfterEndingOffer;
    let baseline = fixture.mac_event_count(after).await?;
    let first = provider_raise(&target, &session, 781, ProviderAsk::Approval)?;
    let second = provider_raise(&target, &session, 782, ProviderAsk::Approval)?;
    for request in [&first, &second] {
        require_receipt(raise(socket, &target.organization_id, request.clone()).await?)?;
    }

    fixture.decide_distinct(first.request_id(), 1).await?;
    let mut reader = EndingReader {
        target: target.clone(),
        request: first,
        unanswered: None,
        received: None,
    };
    let frame = receive_frame(socket).await?;
    reader.accept(socket, frame).await?;
    wait_without_frame(socket, fixture.wait_mac_event_count(after, baseline + 1)).await?;
    observe_received(fixture, &reader.request).await?;

    let paused = MacDeliveryEvent::BeforeEndingOffer;
    fixture.hold_mac_event(paused).await?;
    fixture.decide_distinct(second.request_id(), 2).await?;
    wait_without_frame(socket, fixture.wait_mac_event_hold(paused)).await?;
    crate::approval_link_scenarios::require_owed(fixture, &second).await?;
    renew_holder(fixture, socket).await?;
    let mut recovered = EndingReader {
        target,
        request: second,
        unanswered: reader.received.clone(),
        received: None,
    };
    let frame = receive_frame(socket).await?;
    fixture.release_mac_event(paused).await?;
    // The original live path must step aside while recovery owns this request.
    wait_without_frame(socket, fixture.wait_mac_event_count(after, baseline + 2)).await?;
    recovered.accept(socket, frame).await?;
    wait_without_frame(socket, fixture.wait_mac_event_count(recovery, prior + 2)).await?;
    observe_received(fixture, &recovered.request).await?;
    // Three completions: live, recovered and the superseded live attempt.
    wait_without_frame(socket, fixture.wait_mac_event_count(after, baseline + 3)).await?;

    let drain = Statement {
        sql: "SELECT drain_due_at FROM mail_workspace_drains WHERE workspace_id=?",
        args: vec![SqlValue::Text(workspace.to_string())],
    };
    let held = fixture.read(drain.clone()).await?;
    assert!(matches!(held.rows.as_slice(), [row] if matches!(row.as_slice(), [SqlValue::Text(_)])));
    wait_without_frame(socket, finish_drain()).await?;
    assert_eq!(fixture.read(drain).await?.rows, [vec![SqlValue::Null]]);
    heartbeat(socket).await?;
    assert_eq!(fixture.mac_event_count(after).await?, baseline + 3);
    observe_received(fixture, &reader.request).await?;
    observe_received(fixture, &recovered.request).await
}
