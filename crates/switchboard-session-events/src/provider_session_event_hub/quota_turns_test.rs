use super::*;
use session_event_model::{InputId, StopReason, TurnOutcome};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

#[test]
fn quota_stall_is_live_claude_only_idempotent_and_scoped_to_one_turn() {
    let hub = ProviderSessionEventHub::new(
        Arc::new(router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH)),
        Arc::new(crate::registration_scope_test::StubRegistrationScopeLookup),
    );
    let count = Arc::new(AtomicUsize::new(0));
    let observed = count.clone();
    assert!(hub.install_quota_listener(move |_, _| {
        observed.fetch_add(1, Ordering::Relaxed);
    }));
    let start = |id: &str| {
        Fact::Event(SessionEvent::TurnStarted {
            turn_id: id.into(),
            input_id: InputId::generate(),
        })
    };
    let usage = |text: &str| SessionEvent::ItemStarted {
        item: SessionItem {
            item_id: "usage".into(),
            kind: SessionItemKind::Usage,
            text: Some(text.into()),
        },
    };
    let rejected = usage(r#"{"_meta":{"_claude/rateLimit":{"status":"rejected"}}}"#);
    let turn = "one".parse().expect("turn");
    for endpoint in ["codex-local", "antigravity-local", "claude-local"] {
        let key = SessionLogKey::for_hub_session("service", endpoint, "session");
        let send = |fact| hub.quota_turns.observe(key.clone(), &[fact]);
        send(Fact::Event(rejected.clone()));
        send(start("one"));
        send(Fact::ReplayedEvent(rejected.clone()));
        for other in [
            r#"{"_meta":{"_claude/rateLimit":{}}}"#,
            r#"{"_meta":{"_claude/rateLimit":{"status":"allowed"}}}"#,
            r#"{"_meta":{"_claude/rateLimit":{"status":"allowed_warning"}}}"#,
            "rejected",
        ] {
            send(Fact::Event(usage(other)));
        }
        assert!(!hub.turn_stalled_on_quota(&key, &turn));
        send(Fact::Event(rejected.clone()));
        send(Fact::Event(rejected.clone()));
        assert_eq!(
            hub.turn_stalled_on_quota(&key, &turn),
            endpoint == "claude-local"
        );
        assert!(!hub.turn_stalled_on_quota(&key, &"two".parse().expect("turn")));
        send(Fact::Event(SessionEvent::TurnEnded {
            turn_id: "one".into(),
            outcome: TurnOutcome::Ended {
                stop_reason: StopReason::EndTurn,
                local_cause: None,
            },
        }));
        assert!(!hub.turn_stalled_on_quota(&key, &turn));
        send(start("two"));
        assert!(!hub.turn_stalled_on_quota(&key, &"two".parse().expect("turn")));
    }
    assert_eq!(count.load(Ordering::Relaxed), 1);
}
