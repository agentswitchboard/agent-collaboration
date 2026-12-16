use super::*;
use fleet_contracts::mail_link::{
    REMOTE_WORKSPACE_RETRY_ATTEMPTS, WELCOME_MAX_SCAN_PAGES, WindowedDelivery,
};
use hegel::generators as gs;
use workspace_model::central_mail::{MessageBody, MessageRecord};

fn key(index: usize) -> String {
    format!("019f0000-0000-7000-8000-{index:012x}")
}
fn row(index: usize) -> WelcomeScannedDelivery {
    let now = "2026-12-15T00:00:00Z".parse().unwrap();
    let message = MessageRecord::queued_central(
        key(index).parse().unwrap(),
        workspace_ids::SessionRef {
            machine_id: key(1).parse().unwrap(),
            session_id: "fixture".to_owned().try_into().unwrap(),
        },
        MessageBody::Notice { items: vec![] },
        now,
    );
    WelcomeScannedDelivery {
        delivery: WindowedDelivery {
            message,
            expires_at: now,
            target_generation: None,
        },
        cursor: WelcomeRawCursor {
            created_at: "2026-12-15T00:00:00.000Z".into(),
            message_id: key(index),
        },
    }
}

#[test]
fn bounded_scan_and_retry_progress() {
    let mut reach = [0usize; 10];
    hegel::Hegel::new(|case: hegel::TestCase| {
        let failures = case.draw(gs::integers::<usize>().max_value(70));
        let healthy = case.draw(gs::integers::<usize>().max_value(1100));
        let central = case.draw(gs::booleans());
        let direct_only = case.draw(gs::booleans());
        let mut scan = WelcomeScan::default();
        let mut expected = vec![];
        let mut exhausted_budget = false;
        for index in 0..(1 + failures + healthy).min(WELCOME_MAX_SCAN_PAGES * WELCOME_PAGE_SIZE) {
            if index == 999 {
                reach[7] += 1;
            }
            let entry = row(index);
            let before = scan.page.next_cursor.clone();
            let decision = if !WelcomeScan::accepts_body(direct_only, &entry.delivery.message.body)
            {
                reach[0] += 1;
                Ok(false)
            } else if index == 0 {
                reach[1] += 1;
                Err(MailAdmissionFailure::Corrupt(
                    central_storage::CorruptReason::BadValue {
                        column: "sender".into(),
                    },
                ))
            } else if index <= failures {
                Err(MailAdmissionFailure::RemoteWorkspaceUnavailable)
            } else {
                expected.push(key(index));
                Ok(true)
            };
            let stop = scan.admit(entry, decision, false).unwrap();
            assert!(scan.page.next_cursor > before);
            assert_eq!(
                scan.page.next_cursor.as_ref().unwrap().message_id,
                key(index)
            );
            assert_eq!(stop, expected.len() == 250);
            if stop {
                reach[2] += 1;
                exhausted_budget = true;
                break;
            }
        }
        if direct_only && failures + healthy >= 1000 {
            assert_eq!(scan.page.next_cursor, Some(row(999).cursor));
        }
        if central && !exhausted_budget {
            let before = scan.page.next_cursor.clone();
            let result = scan.admit(
                row(1100),
                Err(MailAdmissionFailure::CentralUnavailable(
                    StoreFailure::Unavailable,
                )),
                false,
            );
            assert_eq!(result.is_err(), expected.is_empty());
            assert_eq!(scan.page.next_cursor, before);
            reach[3] += 1;
            if !expected.is_empty() && failures > 12 {
                reach[4] += 1;
            }
        }
        assert_eq!(
            scan.page
                .deliveries
                .iter()
                .map(|d| d.message.message_id.to_string())
                .collect::<Vec<_>>(),
            expected
        );
        let failed = if direct_only { 0 } else { failures };
        assert_eq!(scan.page.remote_unavailable_ids.len(), failed.min(12));
        assert_eq!(
            scan.page
                .remote_unavailable_ids
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>(),
            (1..=failed.min(12)).map(key).collect::<Vec<_>>()
        );
        if failed > 12 {
            assert_eq!(
                scan.page.remote_unavailable_overflow_cursor,
                Some(Some(row(12).cursor))
            );
            reach[5] += 1;
        } else {
            assert!(scan.page.remote_unavailable_overflow_cursor.is_none());
        }
        let mut queue = RemoteRetries::default();
        let mut now = case.draw(
            gs::integers::<i64>()
                .min_value(0)
                .max_value(9_007_199_254_740_991),
        );
        queue.record_scan(&scan.page, None, Some(REMOTE_WORKSPACE_RETRY_ATTEMPTS), now);
        for (remaining, delay) in [(2, 2000), (1, 10000), (0, 30000)] {
            let due = now + delay;
            assert_eq!(queue.next_retry_at_ms, (failed > 0).then_some(due));
            let before = queue.clone();
            for tick in [now, now + 1, due - 1] {
                assert!(!queue.is_retry_due(tick));
            }
            assert_eq!(before, queue);
            assert_eq!(queue.is_retry_due(due), failed > 0);
            if failed > 0 && remaining < 2 {
                reach[8] += 1;
                let mut busy = queue.clone();
                for i in 1..=15 {
                    busy.record_remote_retry(key(2000 + i).parse().unwrap(), None, 3, now + 1);
                    assert_eq!(busy.next_retry_at_ms, Some(due));
                    assert!(!busy.is_retry_due(due - 1));
                }
            }
            if failed > 0 {
                reach[9] += 1;
            }
            now = due;
            queue.next_retry_at_ms = None;
            for (id, _) in queue.remote_retry_items.clone() {
                queue.finish_attempt(&id, true, now);
            }
            if let Some((_, budget)) = queue.take_overflow() {
                assert_eq!(budget, (remaining > 0).then_some(remaining));
                queue.record_scan(&scan.page, None, budget, now);
            }
            assert!(
                queue
                    .remote_retry_items
                    .iter()
                    .all(|(_, n)| *n <= remaining)
            );
            assert_eq!(queue.has_remote_retries(), remaining > 0 && failed > 0);
        }
        assert!(queue.is_empty());
        if failed > 12 {
            reach[6] += 1;
        }
    })
    .settings(hegel::Settings::new().test_cases(2000).seed(Some(167)))
    .run();
    eprintln!(
        "scan reach [filtered, corrupt, early, central, central after overflow, overflow, terminated, raw cap, busy gate, due passes] {reach:?}"
    );
    assert!(reach.into_iter().all(|n| n > 0));
}
