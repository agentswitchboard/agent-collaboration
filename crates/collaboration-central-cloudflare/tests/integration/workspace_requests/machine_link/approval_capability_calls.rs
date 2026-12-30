use super::{Fixture, Result};
use collaboration_central_conformance::approval_link_scenarios::{
    HolderRecoveryOrder, capability_ending_recovery,
};

#[path = "approval_hibernation_restart.rs"]
mod approval_hibernation_restart;

#[tokio::test]
async fn workerd_ending_recovery_waits_for_both_capability_and_run_orders() -> Result<()> {
    for order in [
        HolderRecoveryOrder::RunBeforeCapabilities,
        HolderRecoveryOrder::CapabilitiesBeforeRun,
    ] {
        let fixture = Fixture::with_production_dispatcher().await?;
        let observed = capability_ending_recovery(&fixture, order, 1008).await;
        fixture.close().await?;
        observed?;
    }
    Ok(())
}

#[tokio::test]
async fn workerd_both_owed_kinds_follow_the_socket_capabilities() -> Result<()> {
    let fixture = Fixture::with_production_dispatcher().await?;
    let result = collaboration_central_conformance::parent_approval_scenarios::both_owed_kinds_follow_the_socket_capabilities(&fixture).await;
    fixture.close().await?;
    result
}

use collaboration_central_conformance::parent_approval_scenarios::{
    LedgerFixture, MacDeliveryEvent, both_live_and_recovered_items_have_one_attempt,
    full_mac_call_ledger_recovers_on_committed_read, unsupported_mac_call_registers_no_wait,
};

impl LedgerFixture for Fixture {
    async fn seed_waiting_page(&self, batch: central_storage::StatementBatch) -> Result<()> {
        let result = self.runtime().run_batch(batch).await?;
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
        let result = self.runtime().control::<bool>("approval-fixture-decide", &serde_json::json!({
            "requestId": request.as_str(), "operationId": operation,
            "personId": collaboration_central_conformance::approval_link_scenarios::FIXTURE_DECIDER,
            "answer": "providerApproval",
        })).await?;
        assert!(result);
        Ok(())
    }
    async fn hold_mac_event(&self, event: MacDeliveryEvent) -> Result<()> {
        assert!(
            self.runtime()
                .control::<bool>("hold-central", &event.control())
                .await?
        );
        Ok(())
    }
    async fn wait_mac_event_hold(&self, event: MacDeliveryEvent) -> Result<()> {
        assert!(
            self.runtime()
                .control::<bool>("until-held-central", &event.control())
                .await?
        );
        Ok(())
    }
    async fn release_mac_event(&self, event: MacDeliveryEvent) -> Result<()> {
        assert!(
            self.runtime()
                .control::<bool>("release-central", &event.control())
                .await?
        );
        Ok(())
    }
    async fn mac_event_count(&self, event: MacDeliveryEvent) -> Result<u64> {
        Ok(self
            .runtime()
            .control::<u64>("mac-delivery-count", &event.control())
            .await?)
    }
    async fn wait_mac_event_count(&self, event: MacDeliveryEvent, count: u64) -> Result<()> {
        assert!(
            self.runtime()
                .control::<bool>("until-mac-delivery-count", &(event.control(), count))
                .await?
        );
        Ok(())
    }
    async fn hibernate_ledger_socket(&self) -> Result<()> {
        <Self as collaboration_central_conformance::approval_link_scenarios::ApprovalLinkFixture>::reopen_after_clock_rollback(self).await
    }
    fn hibernates_ledger_socket(&self) -> bool {
        true
    }
    fn missed_offer_log_count(
        &self,
        request_id: &workspace_ids::ApprovalRequestId,
    ) -> Result<usize> {
        Ok(self
            .host
            .captured_logs()
            .iter()
            .filter(|line| {
                line.contains("approval offer missed") && line.contains(request_id.as_str())
            })
            .count())
    }
    async fn wait_missed_offer_log_count(
        &self,
        request_id: &workspace_ids::ApprovalRequestId,
        count: usize,
    ) -> Result<()> {
        self.host
            .wait_for_logs(|logs| {
                logs.iter()
                    .filter(|line| {
                        line.contains("approval offer missed") && line.contains(request_id.as_str())
                    })
                    .count()
                    >= count
            })
            .await;
        Ok(())
    }
    async fn mac_timer_waits(&self) -> Result<u64> {
        Ok(self.runtime().control::<u64>("mac-call-waits", &()).await?)
    }
}

#[tokio::test]
async fn workerd_live_and_recovered_mac_calls_share_one_attempt() -> Result<()> {
    let fixture = Fixture::with_production_dispatcher().await?;
    let observed = both_live_and_recovered_items_have_one_attempt(&fixture, 1008).await;
    fixture.close().await?;
    observed
}

use collaboration_central_conformance::approval_link_scenarios::ApprovalLinkFixture;
use collaboration_central_conformance::parent_approval_scenarios::missed_ending_offer_scenarios::{
    FirstReply, WaitingHolder, idle_renewal, missed_write, offered_ending,
};

#[tokio::test]
async fn workerd_renewal_reaches_the_only_notice_on_page_ten() -> Result<()> {
    let fixture = Fixture::with_production_dispatcher().await?;
    let observed = collaboration_central_conformance::parent_approval_scenarios::missed_ending_offer_scenarios::last_page_notice(&fixture).await;
    fixture.close().await?;
    observed
}

#[tokio::test]
async fn workerd_reply_save_rollback() -> Result<()> {
    let fixture = Fixture::with_production_dispatcher().await?;
    let observed = collaboration_central_conformance::parent_approval_scenarios::missed_ending_offer_scenarios::reply_save_rollback(&fixture).await;
    fixture.close().await?;
    observed
}

#[tokio::test]
async fn workerd_renewal_after_hibernation_reoffers_a_missed_ending() -> Result<()> {
    use collaboration_central_conformance::parent_approval_scenarios::missed_ending_offer_scenarios::hibernate_between_ending_offers;
    let fixture = Fixture::with_production_dispatcher().await?;
    let observed = hibernate_between_ending_offers(&fixture).await;
    fixture.close().await?;
    observed
}

#[tokio::test]
async fn workerd_missed_through_five_events() -> Result<()> {
    let fixture = Fixture::with_production_dispatcher().await?;
    let observed = collaboration_central_conformance::parent_approval_scenarios::missed_ending_offer_scenarios::missed_through_five_events(&fixture).await;
    fixture.close().await?;
    observed
}

#[tokio::test]
async fn workerd_renewal_during_only_offer() -> Result<()> {
    let fixture = Fixture::with_production_dispatcher().await?;
    let observed = collaboration_central_conformance::parent_approval_scenarios::missed_ending_offer_scenarios::renewal_during_only_offer(&fixture).await;
    fixture.close().await?;
    observed
}

#[tokio::test]
async fn workerd_one_silent_ending_allows_nine_first_attempts_before_its_retry() -> Result<()> {
    use collaboration_central_conformance::parent_approval_scenarios::missed_ending_offer_scenarios::a_silent_ending_leaves_room_for_nine_others;
    let fixture = Fixture::with_production_dispatcher().await?;
    let result = a_silent_ending_leaves_room_for_nine_others(&fixture).await;
    fixture.close().await?;
    result
}

#[tokio::test]
async fn workerd_an_unwritten_ending_reaches_the_same_socket_after_the_deadline() -> Result<()> {
    let fixture = Fixture::with_production_dispatcher().await?;
    let observed = missed_write(&fixture).await;
    fixture.close().await?;
    observed
}

#[tokio::test]
async fn workerd_an_unanswered_ending_is_offered_again_after_the_answer_deadline() -> Result<()> {
    let fixture = Fixture::with_production_dispatcher().await?;
    let observed = offered_ending(&fixture, FirstReply::AnswerDeadline).await;
    fixture.close().await?;
    observed
}

#[tokio::test]
async fn workerd_a_receipted_ending_is_not_repeated_after_renewal_and_mail() -> Result<()> {
    let fixture = Fixture::with_production_dispatcher().await?;
    let observed = offered_ending(&fixture, FirstReply::Received).await;
    fixture.close().await?;
    observed
}

#[tokio::test]
async fn workerd_a_holder_that_was_not_ready_gets_its_ending_on_the_same_socket() -> Result<()> {
    let fixture = Fixture::with_production_dispatcher().await?;
    let observed = offered_ending(&fixture, FirstReply::HolderNotReady).await;
    fixture.close().await?;
    observed
}

#[tokio::test]
async fn workerd_an_ending_survives_unavailable_storage_during_socket_selection() -> Result<()> {
    use collaboration_central_conformance::parent_approval_scenarios::missed_ending_offer_scenarios::interrupted_offer;
    let fixture = Fixture::with_production_dispatcher().await?;
    let point = MacDeliveryEvent::BeforeEndingOffer;
    let observed = interrupted_offer(
        &fixture,
        "storage unavailable during selection",
        point,
        async || {
            fixture
                .runtime()
                .fail_held_machine_restore_after(0, central_storage::StoreFailure::Unavailable)
                .await?;
            fixture.release_mac_event(point).await
        },
        async || Ok(()),
    )
    .await;
    fixture.close().await?;
    observed
}

#[tokio::test]
async fn workerd_an_ending_survives_another_machines_renewal_holding_the_turn() -> Result<()> {
    let fixture = Fixture::with_production_dispatcher().await?;
    let observed = hold_turn_across_write_deadline(&fixture).await;
    fixture.close().await?;
    observed
}

async fn hold_turn_across_write_deadline(fixture: &Fixture) -> Result<()> {
    use super::super::{
        fixture::{approve_machine, grant, receive, send},
        link_boundary::OTHER_MACHINE,
    };
    use central_link_protocol::{CorrelationId, DataFrame, TokenRenewalResult};
    use collaboration_central_conformance::signin_fixtures as signed;
    use fleet_contracts::MachineTokenDecision;
    use reqwest_websocket::{CloseCode, RequestBuilderExt};

    use super::super::typed_calls::{
        assert_probe_answer, invoke_mac, mac_probe, reply_to_mac_probe,
    };
    let mut holder = WaitingHolder::open(fixture).await?;
    let mut first = Box::pin(invoke_mac(fixture, 481));
    let mut second = Box::pin(invoke_mac(fixture, 482));
    let a = tokio::select! {
        early = &mut first => return Err(format!("first probe finished before receipt: {:?}", early?).into()),
        id = mac_probe(holder.socket(), 481) => id?,
    };
    let b = tokio::select! {
        early = &mut second => return Err(format!("second probe finished before receipt: {:?}", early?).into()),
        id = mac_probe(holder.socket(), 482) => id?,
    };
    holder.hold_first_write(fixture).await?;

    let enrollment = approve_machine(
        &fixture.host,
        &fixture.client,
        OTHER_MACHINE,
        "019f0000-0000-7000-8000-00000000ce71",
        fixture.now_seconds(),
    )
    .await?;
    let fresh = async || -> Result<String> {
        let MachineTokenDecision::Grant {
            decided_at,
            grant_expires_at,
            ..
        } = grant(&fixture.host, &fixture.client, &enrollment).await?
        else {
            return Err("second machine grant refused".into());
        };
        signed::machine_token(
            fixture.organization.as_str(),
            OTHER_MACHINE,
            enrollment.as_str(),
            decided_at.0,
            grant_expires_at.0,
        )
    };
    let mut other = fixture
        .client
        .get(fixture.link_url(fixture.organization.as_str()))
        .bearer_auth(fresh().await?)
        .upgrade()
        .send()
        .await?
        .into_websocket()
        .await?;
    assert!(
        matches!(receive(&mut other).await?, DataFrame::Welcome {machine_id,..} if machine_id.as_str() == OTHER_MACHINE)
    );
    let token = fresh().await?;
    let runtime = fixture.runtime();
    let point = "beforeRenewalApplyingSample";
    assert!(runtime.control::<bool>("hold-central", &point).await?);
    let correlation: CorrelationId = "019f0000-0000-7000-8000-00000000ce72".parse()?;
    send(
        &mut other,
        &DataFrame::RenewMachineToken {
            correlation_id: correlation.clone(),
            token: token.try_into()?,
        },
    )
    .await?;
    tokio::select! {
        held = runtime.control::<bool>("until-held-central", &point) => assert!(held?),
        early = receive(&mut other) => {
            return Err(format!("renewal answered before holding the turn: {:?}", early?).into());
        }
    }
    assert_eq!(runtime.control::<usize>("admission-waiting", &()).await?, 0);
    fixture
        .release_mac_event(MacDeliveryEvent::BeforeEndingSocketWrite)
        .await?;
    assert!(
        runtime
            .control::<bool>("until-admission-waiting", &1_usize)
            .await?
    );
    reply_to_mac_probe(holder.socket(), a.clone(), 481).await?;
    reply_to_mac_probe(holder.socket(), b.clone(), 482).await?;
    assert!(
        runtime
            .control::<bool>("until-admission-waiting", &3_usize)
            .await?
    );
    for id in [a, b] {
        assert!(!runtime.control::<bool>("typed-mac-waiting", &id).await?);
    }
    fixture.advance(6).await?;
    assert!(runtime.control::<bool>("release-central", &point).await?);
    assert!(
        matches!(receive(&mut other).await?, DataFrame::MachineTokenRenewal {
        correlation_id, result: TokenRenewalResult::Renewed { .. },
    } if correlation_id == correlation)
    );
    other.close(CloseCode::Normal, None).await?;
    assert_probe_answer(first.await?, 481).await?;
    assert_probe_answer(second.await?, 482).await?;
    holder.require_first_delivery(fixture).await
}

#[tokio::test]
async fn workerd_idle_renewal_leaves_approval_storage_and_retained_alarm_unchanged() {
    use collaboration_central_conformance::approval_dispatch_rollback::ApprovalWriteTrace;

    let fixture = Fixture::with_production_dispatcher()
        .await
        .expect("start Worker fixture");
    let runtime = fixture.runtime();
    // A publication that writes back the same deadline is invisible here.
    let alarm = async || -> Result<(Option<i64>, u64)> {
        Ok((
            runtime.control("raw-alarm-time", &()).await?,
            runtime.control("raw-alarm-count", &()).await?,
        ))
    };
    let observed = idle_renewal(
        &fixture,
        async || {
            let no_fault = None::<std::num::NonZeroUsize>;
            assert!(runtime.control::<bool>("approval-write-probe-arm", &no_fault).await?);
            alarm().await
        },
        async |before| {
            let trace = runtime.control::<Option<ApprovalWriteTrace>>("approval-write-probe-trace", &()).await?;
            let after = alarm().await?;
            let writes = trace.as_ref().map_or(0, Vec::len);
            eprintln!("idle workerd renewal: approval writes={writes}, (alarm, callbacks) {before:?} -> {after:?}");
            assert_eq!(writes, 0, "{trace:?}");
            assert_eq!(after, before);
            Ok(())
        },
    ).await;
    fixture.close().await.expect("close Worker fixture");
    observed.expect("Worker scenario");
}

#[tokio::test]
async fn workerd_full_mac_call_ledger_recovers_after_a_committed_read() -> Result<()> {
    let fixture = Fixture::with_production_dispatcher().await?;
    let observed = full_mac_call_ledger_recovers_on_committed_read(&fixture).await;
    fixture.close().await?;
    observed
}

#[tokio::test]
async fn workerd_unsupported_mac_call_starts_no_controlled_timer_wait() -> Result<()> {
    let fixture = Fixture::with_production_dispatcher().await?;
    let observed = unsupported_mac_call_registers_no_wait(&fixture).await;
    fixture.close().await?;
    observed
}
