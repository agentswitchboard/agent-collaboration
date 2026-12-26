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

#[tokio::test]
async fn central_faults_never_rearm_other_parked_results() {
    let mut f = Fixture::idle_start().await;
    f.traffic.refuse_all = true;
    f.controls
        .snapshots
        .change_siblings
        .store(true, Ordering::SeqCst);
    f.event().await;
    assert_eq!(f.traffic.central_faults.len(), 4);

    let settle = |serial| {
        let service = f.account.0.clone();
        let body = SettleMachineOnboardingCeremony {
            ceremony_id: f.begin(serial).ceremony_id,
            outcome: OnboardingSettlementWire::Failed {
                error_code: "profile_sync_failed".into(),
            },
        };
        tokio::spawn(async move {
            service
                .report::<SettleMachineOnboardingCeremonyRpc>(body, |_| false)
                .await
        })
    };
    let owed = [settle(301), settle(302)];
    for (attempt, seconds) in [(1, 1), (2, 2), (3, 4), (4, 8)] {
        let at = f.clock.monotonic_now() + Duration::from_secs(seconds);
        f.drive_until(|f| {
            f.clock
                .active_waits()
                .iter()
                .filter(|w| w.deadline == at)
                .count()
                == 3
        })
        .await;
        assert_eq!(f.traffic.central_faults.len(), 6);
        assert!(f.traffic.central_faults.values().all(|n| *n == attempt));
        f.advance(seconds);
    }
    f.drive_until(|f| f.traffic.central_faults.values().all(|n| *n == 5) && f.passes() >= 7)
        .await;
    let before = f.passes();
    f.advance(3600);
    f.drive_until(|f| f.passes() > before).await;
    assert!(f.clock.active_waits().is_empty());
    assert!(f.traffic.central_faults.values().all(|n| *n == 5));
    assert!(owed.iter().all(|task| !task.is_finished()));

    f.traffic.refuse_all = false;
    let service = f.account.0.clone();
    let body = SettleMachineOnboardingCeremony {
        ceremony_id: f.begin(303).ceremony_id,
        outcome: OnboardingSettlementWire::Failed {
            error_code: "profile_sync_failed".into(),
        },
    };
    let good = tokio::spawn(async move {
        service
            .report::<SettleMachineOnboardingCeremonyRpc>(body, |_| false)
            .await
    });
    f.drive_until(|f| {
        f.traffic.snapshots.len() == 4 && f.settlements.len() == 3 && f.passes() > before + 1
    })
    .await;
    for task in owed.into_iter().chain([good]) {
        assert!(matches!(
            task.await.expect("settlement task"),
            Some((SettleMachineOnboardingCeremonyReply::Accepted {}, false))
        ));
    }
    for kind in [
        HarnessAccountKindWire::Claude,
        HarnessAccountKindWire::Antigravity,
        HarnessAccountKindWire::Grok,
        HarnessAccountKindWire::Cursor,
    ] {
        assert_eq!(
            f.traffic
                .snapshots
                .iter()
                .filter(|s| s.harness == kind)
                .count(),
            1
        );
    }
    // The normal follow-up quota check must not publish any of them again.
    f.fire(f.clock.monotonic_now() + Duration::from_secs(300))
        .await;
    assert_eq!(
        (f.traffic.snapshots.len(), f.traffic.settlement_attempts),
        (4, 3)
    );
    assert!(f.clock.active_waits().is_empty());
    f.stop().await;
}
