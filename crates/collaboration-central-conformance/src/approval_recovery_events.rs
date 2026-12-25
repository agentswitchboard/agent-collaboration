//! Reconciliation and repeated recovery on the original physical connection.
use super::*;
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
