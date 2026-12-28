use super::{
    Cell, NativeApprovalFixture, RefCell, Result, signed_clock, start_session_link_fixture,
};
use collaboration_central_conformance::approval_link_scenarios::{
    HolderRecoveryOrder, capability_ending_recovery,
};

#[tokio::test]
async fn tokio_ending_recovery_waits_for_both_capability_and_run_orders() -> Result<()> {
    for order in [
        HolderRecoveryOrder::RunBeforeCapabilities,
        HolderRecoveryOrder::CapabilitiesBeforeRun,
    ] {
        let fixture = NativeApprovalFixture {
            link: start_session_link_fixture(signed_clock()?).await?,
            before_alarm: Cell::new(0),
            delivery_answer: RefCell::default(),
            before_write: RefCell::default(),
            notice_recovery: RefCell::default(),
        };
        let observed = capability_ending_recovery(&fixture, order, 1002).await;
        fixture.link.close().await?;
        observed?;
    }
    Ok(())
}

#[tokio::test]
async fn tokio_both_owed_kinds_follow_the_socket_capabilities() -> Result<()> {
    let fixture = NativeApprovalFixture {
        link: start_session_link_fixture(signed_clock()?).await?,
        before_alarm: Cell::new(0),
        delivery_answer: RefCell::default(),
        before_write: RefCell::default(),
        notice_recovery: RefCell::default(),
    };
    let result = collaboration_central_conformance::parent_approval_scenarios::both_owed_kinds_follow_the_socket_capabilities(&fixture).await;
    fixture.link.close().await?;
    result
}

use collaboration_central_conformance::parent_approval_scenarios::{
    LedgerFixture, MacDeliveryEvent, both_live_and_recovered_items_have_one_attempt,
    full_mac_call_ledger_recovers_on_committed_read,
};
use fleet_runtime::PausePoint as LedgerPause;

fn native_mac_event(event: MacDeliveryEvent) -> LedgerPause {
    match event {
        MacDeliveryEvent::BeforeEndingOffer => LedgerPause::BeforeMacEndingOffer,
        MacDeliveryEvent::BeforeEndingSocketWrite => LedgerPause::BeforeApprovalEndingWrite,
        MacDeliveryEvent::AfterEndingOffer => LedgerPause::AfterMacEndingOffer,
        MacDeliveryEvent::BeforeNoticeOffer => LedgerPause::BeforeMacNoticeOffer,
        MacDeliveryEvent::AfterNoticeOffer => LedgerPause::AfterMacNoticeOffer,
        MacDeliveryEvent::EndingRecoveryStarted => LedgerPause::MacEndingRecoveryStarted,
        MacDeliveryEvent::EndingRecoveryFinished => LedgerPause::MacEndingRecoveryFinished,
        MacDeliveryEvent::RegistrationRecoveryScheduled => {
            LedgerPause::MacEndingRegistrationRecoveryScheduled
        }
    }
}

impl LedgerFixture for NativeApprovalFixture {
    async fn seed_waiting_page(&self, batch: central_storage::StatementBatch) -> Result<()> {
        let result = self
            .link
            .host
            .central(&self.link.organization_id)
            .await?
            .runtime()
            .statement_host()
            .run_batch(batch)
            .await?;
        assert!(matches!(
            result,
            central_storage::BatchOutcome::Applied { .. }
        ));
        Ok(())
    }
    async fn decide_distinct(
        &self,
        request: &workspace_ids::ApprovalRequestId,
        ordinal: u16,
    ) -> Result<()> {
        let operation = format!("019f0000-0000-7000-8000-000000a1{ordinal:04x}");
        let mut decision = super::fixture_decision(request)?;
        decision.operation_id = operation.parse()?;
        self.link
            .host
            .fixture_decide_approval(&self.link.organization_id, decision)
            .await?;
        Ok(())
    }
    async fn hold_mac_event(&self, event: MacDeliveryEvent) -> Result<()> {
        let runtime = self.link.host.central(&self.link.organization_id).await?;
        self.before_write.replace(Some(
            runtime
                .runtime()
                .pause_points()
                .hold_central(native_mac_event(event)),
        ));
        Ok(())
    }
    async fn wait_mac_event_hold(&self, _event: MacDeliveryEvent) -> Result<()> {
        let mut held = self
            .before_write
            .take()
            .ok_or("missing Mac delivery hold")?;
        held.until_held().await;
        self.before_write.replace(Some(held));
        Ok(())
    }
    async fn release_mac_event(&self, _event: MacDeliveryEvent) -> Result<()> {
        self.before_write
            .take()
            .ok_or("missing Mac delivery hold")?
            .release();
        Ok(())
    }
    async fn mac_event_count(&self, event: MacDeliveryEvent) -> Result<u64> {
        let runtime = self.link.host.central(&self.link.organization_id).await?;
        Ok(runtime
            .runtime()
            .pause_points()
            .central_count(native_mac_event(event)))
    }
    async fn wait_mac_event_count(&self, event: MacDeliveryEvent, count: u64) -> Result<()> {
        let runtime = self.link.host.central(&self.link.organization_id).await?;
        runtime
            .runtime()
            .pause_points()
            .until_central_count(native_mac_event(event), count)
            .await;
        Ok(())
    }
    fn missed_offer_log_count(
        &self,
        request_id: &workspace_ids::ApprovalRequestId,
    ) -> Result<usize> {
        super::approval_erasure_cases::CapturedOfferLogs::missed_offer_count(request_id)
    }
    async fn mac_timer_waits(&self) -> Result<u64> {
        Ok(0)
    }
}

async fn ledger_fixture() -> Result<NativeApprovalFixture> {
    Ok(NativeApprovalFixture {
        link: start_session_link_fixture(signed_clock()?).await?,
        before_alarm: Cell::new(0),
        delivery_answer: RefCell::default(),
        before_write: RefCell::default(),
        notice_recovery: RefCell::default(),
    })
}

#[tokio::test]
async fn tokio_live_and_recovered_mac_calls_share_one_attempt() -> Result<()> {
    let fixture = ledger_fixture().await?;
    let observed = both_live_and_recovered_items_have_one_attempt(&fixture, 1002).await;
    fixture.link.close().await?;
    observed
}

use collaboration_central_conformance::approval_link_scenarios::ApprovalLinkFixture;
use collaboration_central_conformance::parent_approval_scenarios::missed_ending_offer_scenarios::{
    FirstReply, idle_renewal, interrupted_offer, missed_write, offered_ending,
};

#[tokio::test]
async fn tokio_renewal_reaches_the_only_notice_on_page_ten() -> Result<()> {
    let fixture = ledger_fixture().await?;
    let observed = collaboration_central_conformance::parent_approval_scenarios::missed_ending_offer_scenarios::last_page_notice(&fixture).await;
    fixture.link.close().await?;
    observed
}

#[tokio::test]
async fn tokio_reply_save_rollback() -> Result<()> {
    let fixture = ledger_fixture().await?;
    let observed = collaboration_central_conformance::parent_approval_scenarios::missed_ending_offer_scenarios::reply_save_rollback(&fixture).await;
    fixture.link.close().await?;
    observed
}

#[tokio::test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "The checks run inside closures of this test."
)]
async fn tokio_lost_commit_reply_is_followed_by_a_read_and_no_second_answer() -> Result<()> {
    use collaboration_central_conformance::parent_approval_scenarios::missed_ending_offer_scenarios::reply_save_fault;
    let fixture = ledger_fixture().await?;
    let owner = fixture
        .link
        .host
        .central(&fixture.link.organization_id)
        .await?;
    let store = owner.runtime().statement_host();
    let probe = store.approval_write_probe();
    let observed = reply_save_fault(
        &fixture,
        async || {
            probe.lose_next_commit_reply();
            Ok(())
        },
        || {
            let trace = probe
                .trace()
                .ok_or("no loan reconciled the committed answer")?;
            assert!(trace.is_empty(), "reconciliation wrote again: {trace:?}");
            Ok(())
        },
    )
    .await;
    fixture.link.close().await?;
    observed
}

#[tokio::test]
async fn tokio_missed_through_five_events() -> Result<()> {
    let fixture = ledger_fixture().await?;
    let observed = collaboration_central_conformance::parent_approval_scenarios::missed_ending_offer_scenarios::missed_through_five_events(&fixture).await;
    fixture.link.close().await?;
    observed
}

#[tokio::test]
async fn tokio_renewal_during_only_offer() -> Result<()> {
    let fixture = ledger_fixture().await?;
    let observed = collaboration_central_conformance::parent_approval_scenarios::missed_ending_offer_scenarios::renewal_during_only_offer(&fixture).await;
    fixture.link.close().await?;
    observed
}

#[tokio::test]
async fn tokio_one_silent_ending_allows_nine_first_attempts_before_its_retry() -> Result<()> {
    use collaboration_central_conformance::parent_approval_scenarios::missed_ending_offer_scenarios::a_silent_ending_leaves_room_for_nine_others;
    let fixture = ledger_fixture().await?;
    let result = a_silent_ending_leaves_room_for_nine_others(&fixture).await;
    fixture.link.close().await?;
    result
}

#[tokio::test]
async fn tokio_an_unwritten_ending_reaches_the_same_socket_after_the_deadline() -> Result<()> {
    let fixture = ledger_fixture().await?;
    let observed = missed_write(&fixture).await;
    fixture.link.close().await?;
    observed
}

#[tokio::test]
async fn tokio_an_unanswered_ending_is_offered_again_after_the_answer_deadline() -> Result<()> {
    let fixture = ledger_fixture().await?;
    let observed = offered_ending(&fixture, FirstReply::AnswerDeadline).await;
    fixture.link.close().await?;
    observed
}

#[tokio::test]
async fn tokio_a_receipted_ending_is_not_repeated_after_renewal_and_mail() -> Result<()> {
    let fixture = ledger_fixture().await?;
    let observed = offered_ending(&fixture, FirstReply::Received).await;
    fixture.link.close().await?;
    observed
}

#[tokio::test]
async fn tokio_a_holder_that_was_not_ready_gets_its_ending_on_the_same_socket() -> Result<()> {
    let fixture = ledger_fixture().await?;
    let observed = offered_ending(&fixture, FirstReply::HolderNotReady).await;
    fixture.link.close().await?;
    observed
}

#[tokio::test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "The checks run inside closures of this test."
)]
async fn tokio_an_ending_survives_unavailable_storage_during_socket_selection() -> Result<()> {
    let fixture = ledger_fixture().await?;
    let runtime = fixture
        .link
        .host
        .central(&fixture.link.organization_id)
        .await?;
    let attachment = runtime
        .admit_machine_connection(&fixture.link.token)
        .await?
        .map_err(|_| "fixture admission refused")?
        .attachment();
    let point = MacDeliveryEvent::BeforeEndingOffer;
    let observed = interrupted_offer(
        &fixture,
        "storage unavailable after claim",
        point,
        async || {
            // The selector claims the debt on this socket before restoring its authority.
            runtime.fail_machine_restore_after(0, central_storage::StoreFailure::Unavailable);
            fixture.release_mac_event(point).await
        },
        async || {
            // An unused one-shot fault would fail this first restore after the
            // completed offer. No other socket work runs between the two.
            assert!(
                matches!(
                    runtime.restore_machine_connection(&attachment).await,
                    Ok(Ok(_))
                ),
                "selection did not consume the restore fault before renewal"
            );
            Ok(())
        },
    )
    .await;
    fixture.link.close().await?;
    observed
}

#[tokio::test]
async fn tokio_an_ending_survives_another_machines_renewal_holding_the_turn() -> Result<()> {
    let fixture = ledger_fixture().await?;
    let observed = hold_turn_across_write_deadline(&fixture).await;
    fixture.link.close().await?;
    observed
}

async fn hold_turn_across_write_deadline(fixture: &NativeApprovalFixture) -> Result<()> {
    use super::super::typed_calls::{start_mac_call, answer_mac_call, expect_probe_reply};
    use super::super::fixture::INSTALLATION;
    use collaboration_central_conformance::parent_approval_scenarios::missed_ending_offer_scenarios::WaitingHolder;

    let link = &fixture.link;
    let mut holder = WaitingHolder::open(fixture).await?;
    let first = start_mac_call(link, holder.socket(), 481).await?;
    let second = start_mac_call(link, holder.socket(), 482).await?;
    holder.hold_first_write(fixture).await?;
    hold_other_renewal(fixture, async || {
        answer_mac_call(holder.socket(), &first.correlation, INSTALLATION, 481).await?;
        answer_mac_call(holder.socket(), &second.correlation, INSTALLATION, 482).await?;
        expect_probe_reply(first, 481).await?;
        expect_probe_reply(second, 482).await?;
        Ok(())
    })
    .await?;
    holder.require_first_delivery(fixture).await
}

#[path = "generated_approval_delivery.rs"]
mod generated_approval_delivery;

// A second machine holds the turn without retiring the socket under observation.
async fn hold_other_renewal(
    fixture: &NativeApprovalFixture,
    while_held: impl AsyncFnOnce() -> Result<()>,
) -> Result<()> {
    use super::super::fixture::{OTHER_MACHINE, receive, send};
    use central_link_protocol::{CorrelationId, DataFrame, LinkFrame, TokenRenewalResult};
    use reqwest_websocket::{CloseCode, RequestBuilderExt};
    let link = &fixture.link;
    let (enrollment, initial) = link
        .grant_machine(OTHER_MACHINE, "019f0000-0000-7000-8000-00000000ce71")
        .await?;
    let mut other = link
        .client()?
        .get(link.url(link.organization_id.as_str()))
        .bearer_auth(initial)
        .upgrade()
        .send()
        .await?
        .into_websocket()
        .await?;
    assert!(matches!(
        receive(&mut other).await?,
        LinkFrame::Data(DataFrame::Welcome { .. })
    ));
    let token = link.grant_machine_token(OTHER_MACHINE, &enrollment).await?;
    let runtime = link.host.central(&link.organization_id).await?;
    let mut applying = link.hold_next_machine_renewal().await?;
    let correlation: CorrelationId = "019f0000-0000-7000-8000-00000000ce72".parse()?;
    send(
        &mut other,
        &LinkFrame::Data(DataFrame::RenewMachineToken {
            correlation_id: correlation.clone(),
            token: token.try_into()?,
        }),
    )
    .await?;
    tokio::select! {
        () = applying.until_held() => {}
        early = receive(&mut other) => {
            return Err(format!("renewal answered before holding the turn: {:?}", early?).into());
        }
    }
    assert_eq!(runtime.runtime().admission_waiting_now(), 0);
    fixture
        .release_mac_event(MacDeliveryEvent::BeforeEndingSocketWrite)
        .await?;
    runtime.runtime().until_admission_waiting(1).await;
    while_held().await?;
    fixture.advance(6).await?;
    applying.release();
    assert!(
        matches!(receive(&mut other).await?, LinkFrame::Data(DataFrame::MachineTokenRenewal {
        correlation_id, result: TokenRenewalResult::Renewed { .. },
    }) if correlation_id == correlation)
    );
    other.close(CloseCode::Normal, None).await?;
    Ok(())
}

#[tokio::test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "The checks run inside closures of this test."
)]
async fn tokio_idle_renewal_leaves_approval_storage_and_alarm_untouched() -> Result<()> {
    let fixture = ledger_fixture().await?;
    let runtime = fixture
        .link
        .host
        .central(&fixture.link.organization_id)
        .await?;
    let store = runtime.runtime().statement_host();
    let observed = idle_renewal(
        &fixture,
        async || {
            store.approval_write_probe().arm(None);
            Ok(store.subscribe_alarm())
        },
        async |alarm: tokio::sync::watch::Receiver<Option<runtime_primitives::SyncTime>>| {
            let trace = store.approval_write_probe().trace();
            let published = alarm.has_changed()?;
            let writes = trace.as_ref().map_or(0, Vec::len);
            eprintln!("idle Tokio renewal: approval writes={writes}, alarm published={published}");
            assert_eq!(writes, 0, "{trace:?}");
            assert!(!published, "idle renewal republished the alarm");
            Ok(())
        },
    )
    .await;
    fixture.link.close().await?;
    observed
}

#[tokio::test]
async fn tokio_full_mac_call_ledger_recovers_after_a_committed_read() -> Result<()> {
    let fixture = ledger_fixture().await?;
    let observed = full_mac_call_ledger_recovers_on_committed_read(&fixture).await;
    fixture.link.close().await?;
    observed
}

#[tokio::test]
async fn tokio_live_and_renewed_approval_endings_finish_during_a_blocked_drain() -> Result<()> {
    let fixture = ledger_fixture().await?;
    let observed = super::super::reply_due_work::blocked_drain::exercise_approval_renewal(
        &fixture.link,
        &fixture,
    )
    .await;
    fixture.link.close().await?;
    observed
}
