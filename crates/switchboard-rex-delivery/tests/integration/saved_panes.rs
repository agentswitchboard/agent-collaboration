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
async fn switched_off_rex_is_asked_nothing_and_the_chat_is_remembered() {
    let mut rig = Rig::start(
        Arc::new(FakeRex::default()),
        Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH)),
        RexFallbackConfig::default(),
    );
    assert!(!rig.bind(1).await);
    assert!(rig.fake.state().calls.is_empty() && rig.fake.state().saved.is_empty());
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
}

#[tokio::test]
async fn live_terminal_status_retries_failed_load_and_checks_the_current_chat() {
    use switchboard_rex_delivery::{
        domain::OpenChat,
        registrar::LiveTerminalPresence::{Absent, Live, Unknown},
    };
    let first = Rig::new(false).await;
    first.fake.state().failure = Some("load");
    let mut next = first.restarted(RexFallbackConfig {
        enabled: true,
        ..Default::default()
    });
    next.drive(0).await;
    let services = &next.registrar.services;
    let target = session(1);
    assert_eq!(services.live_terminal_status(&target).await, Unknown);
    next.fake.state().failure = None;
    assert_eq!(services.live_terminal_status(&target).await, Live);
    assert_eq!(services.live_terminal_status(&session(2)).await, Absent);
    next.fake.state().failure = Some("ps");
    assert_eq!(services.live_terminal_status(&target).await, Unknown);
    next.fake.state().failure = Some("load");
    for (open, expected) in [
        (OpenChat::NoAnswer, Unknown),
        (OpenChat::Is(session(2).session_id), Absent),
        (OpenChat::Is(target.session_id.clone()), Live),
    ] {
        next.fake.state().open_chat = open;
        assert_eq!(services.live_terminal_status(&target).await, expected);
    }
    next.fake.state().started = None;
    assert_eq!(services.live_terminal_status(&target).await, Absent);
}
