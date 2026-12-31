//! What outlives the Router, and what everybody can read about a chat in Rex.
use super::{Rig, direct, id, session};
use router_clock::ManualClock;
use std::sync::Arc;
use switchboard_rex_delivery::{
    binding_registry::RexChatState,
    domain::{ComposerState, RexFallbackConfig},
    test_support::FakeRex,
};

#[tokio::test]
async fn after_a_router_restart_a_saved_pane_is_used_only_while_it_exists() {
    let config = RexFallbackConfig {
        enabled: true,
        ..Default::default()
    };
    for (gone, change) in [
        (false, None),
        (true, Some("closed")),
        (true, Some("instance")),
        (true, Some("ended")),
        (true, Some("reused")),
        // Rex may answer later. Until then the pane stays saved, and no line is sent.
        (false, Some("silent")),
        (false, Some("busy")),
    ] {
        let first = Rig::configured(config.clone()).await;
        {
            let mut rex = first.fake.state();
            rex.focused = false;
            match change {
                Some("closed") => rex.closed = true,
                Some("instance") => rex.instance = id(77).parse().unwrap(),
                Some("ended") => rex.started = None,
                Some("reused") => rex.started = Some(99_999),
                Some("silent") => rex.failure = Some("status"),
                Some("busy") => rex.failure = Some("ps"),
                _ => {}
            }
        }
        let mut second = first.restarted(config.clone());
        second.drive(0).await;
        assert_eq!(second.fake.state().saved.is_empty(), gone, "{change:?}");
        second.enqueue(1, direct(1));
        second.drive(0).await;
        assert_eq!(
            second.sent().len(),
            usize::from(change.is_none()),
            "{change:?}"
        );
        if matches!(change, Some("silent" | "busy")) {
            second.fake.state().failure = None;
            second.enqueue(1, direct(1));
            second.drive(0).await;
            assert_eq!(second.sent().len(), 1);
        }
    }
}

#[tokio::test]
async fn a_chat_that_asks_again_keeps_a_binding_that_holds_and_replaces_one_that_does_not() {
    let rig = Rig::new(false).await;
    let bound = || {
        rig.registrar
            .services
            .registry
            .get(&session(1))
            .unwrap()
            .binding_id
    };
    let first = bound();
    assert!(rig.bind(1).await);
    assert_eq!(bound(), first);
    // The program was found again without a question to Rex.
    assert_eq!(rig.fake.state().calls, ["ps"]);
    // A full store let its row go. The next command brings it back, with the same binding.
    let kept = std::mem::take(&mut rig.fake.state().saved);
    assert!(rig.bind(1).await);
    assert_eq!(rig.fake.state().saved, kept);
    // A chat that is not admitted any more gets no word that it is bound.
    rig.fake.state().admitted = false;
    assert!(!rig.bind(1).await);
    rig.fake.state().admitted = true;
    rig.fake.state().started = Some(99_999);
    assert!(rig.bind(1).await);
    assert_ne!(bound(), first);
    assert_eq!(rig.fake.state().saved.len(), 1);
    assert_eq!(
        rig.fake.state().saved.first().unwrap().1.binding_id,
        bound()
    );
}

#[tokio::test]
async fn the_last_outcome_and_the_reason_without_a_pane_can_be_read() {
    let mut rig = Rig::new(false).await;
    let status = |rig: &Rig| {
        let mut chats = rig.registrar.services.registry.report();
        assert_eq!(chats.len(), 1);
        chats.pop().unwrap().1
    };
    rig.fake.state().focused = false;
    rig.fake.state().composer = ComposerState::NonEmpty;
    rig.enqueue(1, direct(1));
    rig.drive(1).await;
    let told = status(&rig).last_try.unwrap();
    assert_eq!(told.at_ms, 1000);
    assert_eq!(
        told.outcome.to_string(),
        "something is typed in the chat's input line"
    );
    rig.fake.state().closed = true;
    rig.enqueue(1, direct(1));
    rig.drive(1).await;
    let RexChatState::NotBound(reason) = status(&rig).state else {
        panic!("still bound")
    };
    assert_eq!(reason.to_string(), "the pane was closed or moved");
}

#[tokio::test]
async fn switched_off_nudges_still_verify_and_remember_terminal_presence() {
    let mut rig = Rig::start(
        Arc::new(FakeRex::default()),
        Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH)),
        RexFallbackConfig::default(),
    );
    assert!(!rig.bind(1).await);
    assert!(rig.fake.state().calls.contains(&"status"));
    assert_eq!(rig.fake.state().saved.len(), 1);
    assert!(rig.registrar.services.registry.get(&session(1)).is_none());
    assert_eq!(
        rig.registrar
            .services
            .live_terminal_status(&session(1))
            .await,
        switchboard_rex_delivery::LiveTerminalPresence::Live
    );
    let chats = rig.registrar.services.registry.report();
    let RexChatState::NotBound(reason) = &chats.first().unwrap().1.state else {
        panic!("bound while switched off")
    };
    assert!(reason.to_string().contains("rex_fallback.enabled"));
    rig.enqueue(1, direct(1));
    tokio::select! {
        biased;
        () = &mut rig.worker => {}
        () = std::future::ready(()) => panic!("a switched-off worker keeps running")
    }
    assert!(rig.sent().is_empty());
}

#[tokio::test]
async fn a_new_pane_check_resolves_uncertainty_for_that_chat_only() {
    use switchboard_rex_delivery::LiveTerminalPresence::{Absent, Live, Unknown};
    let rig = Rig::start(
        Arc::new(FakeRex::default()),
        Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH)),
        RexFallbackConfig::default(),
    );
    let services = &rig.registrar.services;
    rig.fake.state().failure = Some("status");
    assert!(!rig.bind(1).await);
    assert!(!rig.bind(2).await);
    assert_eq!(services.live_terminal_status(&session(1)).await, Unknown);
    rig.fake.state().failure = None;
    rig.fake.state().descendant = false;
    assert!(!rig.bind(1).await);
    assert_eq!(services.live_terminal_status(&session(1)).await, Absent);
    assert_eq!(services.live_terminal_status(&session(2)).await, Unknown);
    rig.fake.state().descendant = true;
    assert!(!rig.bind(2).await);
    assert!(!services.registry.is_presence_unknown(&session(2)));
    assert_eq!(services.live_terminal_status(&session(2)).await, Live);
}
