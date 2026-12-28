//! Seven days of waiting lets messages pile up. A session that never answers costs the
//! others only its share of a mark, however many of them there are.
use std::time::Duration;

use central_link_client::ValidatedDeliveryOffer;
use central_link_protocol::{MAX_TIME_LEFT_MS, SOCKET_DIRECT_MAIL_LIMIT, TimeLeft};
use router_clock::RuntimeClock;
use switchboard_machine_core_store::DirectHandoff;

use super::{
    board_notice_fixtures::{
        MINUTE, ScriptedNoticePort, ScriptedSession, TO_FIRST_MARK, before_first_mark,
        custody_over, direct_offer, keep, start, stop, written,
    },
    direct_message_v4_cases::{handoff, open_inbox, single_notice, until_seen},
};

/// More sessions than Central leaves unanswered on one socket.
const STUCK: usize = SOCKET_DIRECT_MAIL_LIMIT + 6;
/// Sorts after every stuck session, so the healthy one is asked last.
const HEALTHY: &str = "zulu";
const HEALTHY_MESSAGE: &str = "019f0000-0000-7000-8000-0000000fffff";

fn stuck_message(index: usize) -> String {
    format!("019f0000-0000-7000-8000-000000{index:06x}")
}

fn stuck_session(index: usize) -> String {
    format!("stuck-{index:03}")
}

fn week_long_offer(
    message: &str,
    target: &str,
) -> Result<ValidatedDeliveryOffer, Box<dyn std::error::Error>> {
    let (message, _) = direct_offer(message, target).into_parts();
    let whole_window = TimeLeft::try_from(MAX_TIME_LEFT_MS)?;
    Ok(ValidatedDeliveryOffer::new(message, Some(whole_window))?)
}

#[tokio::test]
async fn a_healthy_session_is_told_within_the_mark_beside_seventy_that_never_answer() {
    // Arrange: every session has one message with the whole week left.
    let root = tempfile::tempdir().unwrap();
    let database = root.path().join("machine_local.sqlite");
    let clock = before_first_mark();
    let names: Vec<String> = (0..STUCK).map(stuck_session).collect();
    let mut offers: Vec<_> = names
        .iter()
        .enumerate()
        .map(|(index, name)| week_long_offer(&stuck_message(index), name).unwrap())
        .collect();
    offers.push(week_long_offer(HEALTHY_MESSAGE, HEALTHY).unwrap());
    keep(&database, &clock, offers).await;
    let port = ScriptedNoticePort::new(
        names
            .iter()
            .map(|name| (name.as_str(), vec![ScriptedSession::StallsReady; 2]))
            .chain([(HEALTHY, vec![written(&clock)])]),
    );
    let mut store = open_inbox(&database).await;
    let running = start(custody_over(&database, &clock, port.clone()).await);

    // Act: each stalled check runs out at its equal share of the mark. Rounded up to a whole
    // millisecond, one share always ends the check that is waiting.
    clock.advance(TO_FIRST_MARK).unwrap();
    let mark = clock.monotonic_now();
    let sessions = u64::try_from(STUCK + 1).unwrap();
    let share = Duration::from_millis(60_000_u64.div_ceil(sessions));
    for asked in 1..=STUCK {
        port.wait_for_ready_calls(asked).await;
        clock.advance(share).unwrap();
    }
    until_seen(&mut store, HEALTHY_MESSAGE).await;
    let told_after = clock.monotonic_now().saturating_duration_since(mark);
    let failures = stop(running).await;

    // Assert: told inside its first mark, and no stuck message was lost or given up.
    assert!(told_after < MINUTE, "told after {told_after:?}");
    assert_eq!(port.offered(), [single_notice(HEALTHY)]);
    for index in 0..STUCK {
        assert_eq!(
            handoff(&mut store, &stuck_message(index)).await,
            DirectHandoff::Waiting
        );
    }
    assert!(failures.is_empty(), "{failures:?}");
}
