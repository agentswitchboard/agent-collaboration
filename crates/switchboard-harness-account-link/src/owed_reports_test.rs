use super::*;

#[tokio::test]
async fn silent_link_keeps_each_result_until_traffic_or_registration() {
    for cause in ["incoming", "reply", "reconnect"] {
        let mut f = Fixture::idle_start().await;
        f.traffic.silent = true;
        let service = f.account.0.clone();
        let settlement = SettleMachineOnboardingCeremony {
            ceremony_id: f.begin(304).ceremony_id,
            outcome: OnboardingSettlementWire::Failed {
                error_code: "profile_sync_failed".into(),
            },
        };
        let answer = tokio::spawn(async move {
            service
                .report::<SettleMachineOnboardingCeremonyRpc>(settlement, |_| false)
                .await
        });
        let id = ID.parse().expect("workspace");
        f.account.0.queue_failed_syncs_for_test(&id);
        for attempt in 1..=5 {
            f.drive_until(|f| {
                f.traffic.reports.len() == attempt && f.traffic.settlement_attempts == attempt
            })
            .await;
            f.advance(20);
            f.pump();
            if attempt < 5 {
                let delay = 1u64 << (attempt - 1);
                let at = f.clock.monotonic_now() + Duration::from_secs(delay);
                f.drive_until(|f| {
                    f.clock
                        .active_waits()
                        .iter()
                        .filter(|w| w.deadline == at)
                        .count()
                        == 2
                })
                .await;
                f.advance(delay);
            }
        }
        tokio::task::yield_now().await;
        f.advance(3600);
        tokio::task::yield_now().await;
        f.pump();
        assert_eq!(
            (f.traffic.settlement_attempts, f.traffic.reports.len()),
            (5, 5)
        );
        assert!(f.clock.active_waits().is_empty());
        assert!(!answer.is_finished());
        assert!(f.traffic.reports.iter().all(|r| r.target_revision == 1));
        f.traffic.silent = false;
        match cause {
            "incoming" => f.lane.incoming_work_for_test(),
            "reply" => {
                f.readings().floor = Some(500);
                f.event().await;
            }
            _ => {
                f.disconnect().await;
                f.reconnect(false).await;
            }
        }
        f.drive_until(|f| f.traffic.reports.len() == 7 && answer.is_finished())
            .await;
        assert!(matches!(
            answer.await.expect("report task"),
            Some((SettleMachineOnboardingCeremonyReply::Accepted {}, true))
        ));
        assert_eq!(f.traffic.settlement_attempts, 6);
        assert_eq!(f.settlements.len(), 1);
        assert_eq!(
            f.traffic
                .reports
                .iter()
                .map(|r| r.target_revision)
                .collect::<Vec<_>>(),
            [1, 1, 1, 1, 1, 1, 2]
        );
        f.stop().await;
    }
}
