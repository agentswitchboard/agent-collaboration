use super::*;
use Reason::{BelowWeeklyQuotaFloor, CreditsBlockedByPolicy};
use switchboard_account_contracts::{
    CreditBalance,
    CreditUsagePolicy::{Allow, Disallow},
    CreditsSummary, ProfileStatusReason,
};

pub(super) async fn check_pinned_turns(exhausted: ProfileQuotaHealth, unpaid_reason: Reason) {
    let paid = CreditsSummary::Limited {
        balance: CreditBalance::new("58395").unwrap(),
    };
    let zero = CreditsSummary::Limited {
        balance: CreditBalance::new("0").unwrap(),
    };
    let mut remaining = quota(97);
    remaining
        .windows
        .push(QuotaWindow::from_minutes(300, 10, Some(1100)).unwrap());

    for (reading, credits, policy, pool_reason, pin_reason) in [
        (
            &exhausted,
            &paid,
            Disallow,
            BelowWeeklyQuotaFloor,
            CreditsBlockedByPolicy,
        ),
        (
            &exhausted,
            &paid,
            Allow,
            BelowWeeklyQuotaFloor,
            BelowWeeklyQuotaFloor,
        ),
        (
            &exhausted,
            &CreditsSummary::None,
            Disallow,
            unpaid_reason,
            unpaid_reason,
        ),
        (&exhausted, &zero, Disallow, unpaid_reason, unpaid_reason),
        (
            &remaining,
            &paid,
            Disallow,
            BelowWeeklyQuotaFloor,
            BelowWeeklyQuotaFloor,
        ),
    ] {
        let ports = Ports::default();
        let (person, own) = scope(1);
        let request = personal_pool(&person, &own);
        let target = session(&own, "pinned");
        let id = add(&ports, &own, 1).await;
        let ctrl = controller(&ports, 0);
        let (selected, _active) = ctrl
            .select_and_pin_new_session(&request, &target, None, true)
            .await
            .unwrap();
        assert_eq!(selected, id);
        ctrl.set_weekly_floor(id, Some(500)).await.unwrap();
        ctrl.set_credit_usage_policy(id, policy).await.unwrap();
        let observation = ProfileQuotaHealth {
            credits_availability: Some(credits.clone()),
            ..reading.clone()
        };
        ctrl.observe_quota(&request, id, observation, Kind::AuthoritativeFull, false)
            .await
            .unwrap();
        let status = ctrl
            .pool_status_snapshot(&own, &person, None)
            .await
            .unwrap();
        assert_eq!(
            status.pool.reasons,
            [ProfileStatusReason {
                profile_id: id,
                reason: pool_reason
            }]
        );
        let before = ctrl.load_snapshot_for(id).unwrap();
        assert_eq!(before.active_sessions, 1);

        let result = ctrl.acquire_pinned_session(&request, &target, true).await;
        if pin_reason == CreditsBlockedByPolicy {
            assert!(
                matches!(result, Err(ControllerError::Pinned(error))
                if error.profile_id == id && error.reason == CreditsBlockedByPolicy),
                "expected a pinned credit refusal for {credits:?} with {:?}",
                reading.windows
            );
            assert_eq!(ctrl.load_snapshot_for(id).unwrap(), before);
        } else {
            let (same, _turn) = result.unwrap();
            assert_eq!(same, id);
            assert_eq!(ctrl.load_snapshot_for(id).unwrap().active_sessions, 2);
        }
        assert_eq!(ports.pinned_profile(&target).await.unwrap(), Some(id));
        let events = ports.0.events.lock().unwrap();
        let [
            Event::AllAccountsExhausted {
                per_profile_breakdowns,
                ..
            },
            Event::SessionPinnedAccountExhausted {
                session,
                profile_id,
                reason,
                ..
            },
        ] = events.as_slice()
        else {
            panic!("expected pool and pinned exhaustion notices, got {events:?}");
        };
        assert_eq!(per_profile_breakdowns.len(), 1);
        assert_eq!(per_profile_breakdowns.first().unwrap().reason, pool_reason);
        assert_eq!((session, *profile_id, *reason), (&target, id, pin_reason));
    }
}
