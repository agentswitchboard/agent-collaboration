//! A live Claude usage rejection, through the production usage entry, reaches the
//! delegate parent of each session it affects exactly once per exhaustion episode.
#![deny(clippy::wildcard_enum_match_arm)]
use super::*;
use codex_router_host::MessageUnitExhaustionDelivery;
use delivery::{Observations, Routes};

/// What the Claude ACP adapter forwards on a `usage_update` when a turn hits a
/// rejected five-hour window that resets at 201 s.
const REJECTED_USAGE: &str = r#"{"used":1,"size":200000,"_meta":{"_claude/rateLimit":{"status":"rejected","rateLimitType":"five_hour","resetsAt":201}}}"#;

#[tokio::test]
async fn a_live_rejection_notifies_the_pinned_delegates_parent_once_with_its_reset() {
    use AccountRouterHookEvent as Event;
    let mut f = Fixture::new().await;
    f.scope.harness = AccountHarnessKind::Claude;
    let observed = Arc::new(Observations::default());
    let runtime = f
        .runtime(ExhaustionDispatch::new(
            f.scope.machine_id.clone(),
            Routes {
                pins: f.pins.clone(),
                observed: observed.clone(),
                remote: MessageUnitExhaustionDelivery::new(observed.clone(), observed.clone()),
            },
        ))
        .await;
    runtime
        .controller()
        .store()
        .save_profile(&f.profile(3))
        .await
        .unwrap();
    let delegate = f.record("delegate", Some("parent")).await;
    let request = f.request(std::slice::from_ref(&delegate));
    let (id, spec, _guard) = runtime
        .select_and_pin_claude_session(&request, &delegate, None)
        .await
        .unwrap();
    assert_eq!(id, key(3));
    runtime.confirm_claude_launch(&delegate, &spec).unwrap();
    // The same rejection twice in one episode: one notice.
    for _ in 0..2 {
        runtime
            .observe_claude_usage_update(&f.owner, &delegate, REJECTED_USAGE)
            .await
            .unwrap();
    }
    let events = observed.events.lock().unwrap().clone();
    let exhausted: Vec<_> = events
        .iter()
        .filter_map(|event| {
            if let Event::AllAccountsExhausted {
                affected_sessions,
                earliest_reset_at_ms,
                ..
            } = event
            {
                Some((
                    affected_sessions.clone(),
                    *earliest_reset_at_ms,
                    rejected_window_reset(event),
                ))
            } else {
                None
            }
        })
        .collect();
    // The weekly window resets sooner but still has 99% remaining.
    assert_eq!(
        exhausted,
        [(vec![delegate.clone()], Some(201_000), Some(201_000))],
        "{events:?}"
    );
    let notices = observed.local.lock().unwrap();
    assert_eq!(notices.len(), 1, "{notices:?}");
    let (recipient, body) = notices.first().unwrap();
    assert_eq!(recipient.session_id.as_str(), "parent");
    assert_blocking_reset(body);
}

fn assert_blocking_reset(body: &str) {
    assert!(
        body.split_whitespace()
            .any(|field| field == "earliest_reset_at_ms=201000"),
        "{body}"
    );
    assert!(
        body.split_whitespace()
            .any(|field| field == "time_until_earliest_reset_ms=200900"),
        "{body}"
    );
}

/// The reset of the exhausted five-hour window an exhaustion event reports.
fn rejected_window_reset(event: &AccountRouterHookEvent) -> Option<i64> {
    let AccountRouterHookEvent::AllAccountsExhausted {
        per_profile_breakdowns,
        ..
    } = event
    else {
        return None;
    };
    per_profile_breakdowns
        .iter()
        .flat_map(|breakdown| &breakdown.windows)
        .find(|window| window.window_minutes == 300 && window.remaining_bps == 0)
        .and_then(|window| window.resets_at_ms)
}

/// Two delegates on two profiles of one pool. The first profile running out
/// notifies nobody; the second running out exhausts the pool, and one event tells
/// both parents once, including the parent of the delegate on the first profile.
#[tokio::test]
async fn the_last_profile_to_run_out_notifies_the_parents_of_every_delegate_in_the_pool() {
    let mut f = Fixture::new().await;
    f.scope.harness = AccountHarnessKind::Claude;
    let observed = Arc::new(Observations::default());
    let runtime = f
        .runtime(ExhaustionDispatch::new(
            f.scope.machine_id.clone(),
            Routes {
                pins: f.pins.clone(),
                observed: observed.clone(),
                remote: MessageUnitExhaustionDelivery::new(observed.clone(), observed.clone()),
            },
        ))
        .await;
    let controller = runtime.controller();
    let mut delegates = Vec::new();
    for (profile, name, parent) in [
        (3, "delegate-one", "parent-one"),
        (4, "delegate-two", "parent-two"),
    ] {
        // Only this delegate's profile is selectable while it is pinned.
        controller
            .store()
            .save_profile(&f.profile(profile))
            .await
            .unwrap();
        let delegate = f.record(name, Some(parent)).await;
        let request = f.request(std::slice::from_ref(&delegate));
        let (id, spec, _guard) = runtime
            .select_and_pin_claude_session(&request, &delegate, None)
            .await
            .unwrap();
        assert_eq!(id, key(profile));
        runtime.confirm_claude_launch(&delegate, &spec).unwrap();
        controller
            .set_admin_status(id, ProfileAdminStatus::Disabled)
            .await
            .unwrap();
        delegates.push(delegate);
    }
    for profile in [3, 4] {
        controller
            .set_admin_status(key(profile), ProfileAdminStatus::Enabled)
            .await
            .unwrap();
    }
    let exhausted = || -> Vec<Vec<SessionRef>> {
        let events = observed.events.lock().unwrap();
        events
            .iter()
            .filter_map(|event| {
                if let AccountRouterHookEvent::AllAccountsExhausted {
                    affected_sessions, ..
                } = event
                {
                    Some(affected_sessions.clone())
                } else {
                    None
                }
            })
            .collect()
    };
    let [one, two]: &[SessionRef; 2] = delegates.as_slice().try_into().unwrap();
    runtime
        .observe_claude_usage_update(&f.owner, one, REJECTED_USAGE)
        .await
        .unwrap();
    assert!(exhausted().is_empty());
    assert!(observed.local.lock().unwrap().is_empty());
    for _ in 0..2 {
        runtime
            .observe_claude_usage_update(&f.owner, two, REJECTED_USAGE)
            .await
            .unwrap();
    }
    assert_eq!(exhausted(), [delegates.clone()]);
    let mut notices = observed.local.lock().unwrap().clone();
    notices.sort();
    let parents: Vec<_> = notices
        .iter()
        .map(|(parent, _)| parent.session_id.as_str())
        .collect();
    assert_eq!(parents, ["parent-one", "parent-two"]);
    for (_, body) in &notices {
        assert_blocking_reset(body);
    }
}
