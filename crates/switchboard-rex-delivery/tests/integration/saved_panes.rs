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
    let restarted = rig.restarted(RexFallbackConfig::default());
    assert_eq!(
        restarted
            .registrar
            .services
            .live_terminal_status(&session(1))
            .await,
        switchboard_rex_delivery::LiveTerminalPresence::Live
    );
    assert!(matches!(state_of(&restarted), RexChatState::NotBound(after) if &after == reason));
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
    assert!(services.registry.is_presence_unknown(&session(2)));
    assert_eq!(services.live_terminal_status(&session(2)).await, Live);
    rig.fake.state().descendant = true;
    assert!(!rig.bind(2).await);
    assert!(!services.registry.is_presence_unknown(&session(2)));
    assert_eq!(services.live_terminal_status(&session(2)).await, Live);
}

#[tokio::test]
async fn a_closed_pane_clears_an_unverified_claim_without_another_announcement() {
    use switchboard_rex_delivery::LiveTerminalPresence::{Absent, Unknown};
    let rig = Rig::new(false).await;
    let services = &rig.registrar.services;
    rig.fake.state().failure = Some("inspect");
    assert!(!rig.bind(2).await);
    assert_eq!(services.live_terminal_status(&session(2)).await, Unknown);
    rig.fake.state().failure = None;
    rig.fake.state().closed = true;
    assert_eq!(services.live_terminal_status(&session(2)).await, Absent);
    assert!(!services.registry.is_presence_unknown(&session(2)));
}

#[tokio::test]
async fn a_restart_reclassifies_saved_panes_before_reporting_nudge_eligibility() {
    use switchboard_rex_delivery::{
        LiveTerminalPresence::Live,
        domain::{RexNudgeOutcome::Unavailable, RexUnavailableReason as Failure},
    };
    let first = Rig::new(false).await;
    for (enabled, admitted, reason) in [
        (false, true, Failure::FeatureDisabled),
        (true, false, Failure::NotAdmitted),
    ] {
        first.fake.state().admitted = admitted;
        let mut next = first.restarted(RexFallbackConfig {
            enabled,
            ..Default::default()
        });
        if enabled {
            next.drive(0).await;
        }
        let services = &next.registrar.services;
        assert_eq!(services.live_terminal_status(&session(1)).await, Live);
        assert!(
            matches!(state_of(&next), RexChatState::NotBound(Unavailable(actual)) if actual == reason)
        );
        assert!(services.registry.get(&session(1)).is_none());
    }
}

fn state_of(rig: &Rig) -> RexChatState {
    rig.registrar
        .services
        .registry
        .report()
        .pop()
        .unwrap()
        .1
        .state
}

#[tokio::test]
async fn malformed_announcement_fields_are_not_rex_reply_errors() {
    use switchboard_rex_delivery::{
        LiveTerminalPresence,
        domain::{RexInteractiveHarness, RexUnavailableReason as Failure},
        registrar::RexBindRequest,
    };
    let rig = Rig::new(false).await;
    let block = format!("block:{}", id(2));
    for (server, block, field) in [
        ("invalid", block.as_str(), "REX_SERVER"),
        ("unix:///private/test.sock", "invalid", "REX_BLOCK"),
    ] {
        let result = rig
            .registrar
            .bind(RexBindRequest {
                session: session(2),
                harness: RexInteractiveHarness::Codex,
                server,
                block,
                peer_uid: 501,
                peer_pid: 41,
            })
            .await;
        assert_eq!(result, Err(Failure::ProtocolError(field)));
        assert_eq!(
            rig.registrar
                .services
                .live_terminal_status(&session(2))
                .await,
            LiveTerminalPresence::Absent
        );
    }
}

#[tokio::test]
async fn a_later_process_observation_survives_a_second_rex_outage() {
    use switchboard_rex_delivery::{
        LiveTerminalPresence::{Absent, Unknown},
        domain::OpenChat,
    };
    for pid_known in [false, true] {
        let rig = Rig::new(false).await;
        let services = &rig.registrar.services;
        rig.fake.state().failure = Some("inspect");
        assert!(!rig.bind(2).await);
        if pid_known {
            rig.fake.state().failure = Some("ps");
        } else {
            rig.fake.state().failure = None;
            rig.fake.state().open_chat = OpenChat::NoAnswer;
        }
        assert_eq!(services.live_terminal_status(&session(2)).await, Unknown);
        rig.fake.state().failure = Some("unreachable");
        rig.fake.state().started = if pid_known { None } else { Some(99_999) };
        assert_eq!(services.live_terminal_status(&session(2)).await, Absent);
        assert!(!services.registry.is_presence_unknown(&session(2)));
    }
}

#[tokio::test]
async fn a_different_chat_or_run_clears_an_unverified_claim() {
    use switchboard_rex_delivery::{LiveTerminalPresence::Absent, domain::OpenChat};
    let rig = Rig::new(false).await;
    let services = &rig.registrar.services;
    rig.fake.state().open_chat = OpenChat::NoAnswer;
    assert!(!rig.bind(2).await);
    rig.fake.state().open_chat = OpenChat::Is(session(3).session_id);
    assert_eq!(services.live_terminal_status(&session(2)).await, Absent);
    rig.fake.state().open_chat = OpenChat::NeverTold;
    rig.fake.state().failure = Some("status");
    assert!(!rig.bind(2).await);
    rig.fake.state().failure = None;
    rig.fake.state().pid = 42;
    assert_eq!(services.live_terminal_status(&session(2)).await, Absent);
}

#[tokio::test]
async fn saved_presence_without_an_admission_answer_cannot_be_nudged() {
    use switchboard_rex_delivery::{
        LiveTerminalPresence::Live,
        domain::{RexNudgeOutcome::Unavailable, RexUnavailableReason::AdmissionUnknown},
    };
    let rig = Rig::new(false).await;
    rig.fake.state().failure = Some("admission");
    let mut next = rig.restarted(RexFallbackConfig {
        enabled: true,
        ..Default::default()
    });
    next.drive(0).await;
    assert!(matches!(
        state_of(&next),
        RexChatState::NotBound(Unavailable(AdmissionUnknown))
    ));
    assert_eq!(
        next.registrar
            .services
            .live_terminal_status(&session(1))
            .await,
        Live
    );
    next.enqueue(1, direct(1));
    next.drive(1).await;
    assert!(next.sent().is_empty());
}

#[tokio::test]
async fn failed_process_listing_never_turns_a_missing_caller_into_absence() {
    use switchboard_rex_delivery::LiveTerminalPresence::{Absent, Unknown};
    for router_child in [false, true] {
        let rig = Rig::new(false).await;
        let services = &rig.registrar.services;
        rig.fake.state().failure = Some("ancestry");
        assert!(!rig.bind(2).await);
        assert_eq!(services.live_terminal_status(&session(2)).await, Unknown);
        rig.fake.state().failure = None;
        if router_child {
            rig.fake.state().router_pid = Some(40);
        } else {
            rig.fake.state().descendant = false;
            assert_eq!(services.live_terminal_status(&session(2)).await, Unknown);
            rig.fake.state().closed = true;
        }
        assert_eq!(services.live_terminal_status(&session(2)).await, Absent);
        assert!(!services.registry.is_presence_unknown(&session(2)));
    }
}

#[tokio::test]
async fn unresolved_admission_yields_to_pane_closure_and_fresh_admission_evidence() {
    use switchboard_rex_delivery::LiveTerminalPresence::{Absent, Live, Unknown};
    for (admitted, closed, expected) in [
        (true, true, Absent),
        (false, false, Absent),
        (true, false, Live),
    ] {
        let rig = Rig::new(false).await;
        let services = &rig.registrar.services;
        rig.fake.state().failure = Some("admission");
        assert!(!rig.bind(2).await);
        assert_eq!(services.live_terminal_status(&session(2)).await, Unknown);
        if closed {
            rig.fake.state().closed = true;
        } else {
            rig.fake.state().failure = None;
            rig.fake.state().admitted = admitted;
        }
        assert_eq!(services.live_terminal_status(&session(2)).await, expected);
        assert!(services.registry.get(&session(2)).is_none());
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

#[tokio::test]
async fn router_foreground_and_router_spawned_helpers_never_bind_or_nudge_the_pane() {
    use switchboard_rex_delivery::domain::{
        RexInteractiveHarness as Harness, RexNudgeKind, RexUnavailableReason as Failure,
    };

    let enabled = || RexFallbackConfig {
        enabled: true,
        skip_when_focused: false,
        ..Default::default()
    };

    // (i) codex-router is foreground in the Rex tab -> OtherProgramInPane, nothing saved or nudged.
    for harness in [
        Harness::Antigravity,
        Harness::Claude,
        Harness::Codex,
        Harness::Cursor,
    ] {
        let mut rig = Rig::start(
            Arc::new(FakeRex::default()),
            Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH)),
            enabled(),
        );
        {
            let mut s = rig.fake.state();
            s.focused = false;
            s.name = "codex-router".into();
            s.pid = 40;
            s.router_pid = Some(40);
            s.ancestors = Some(vec![41, 40]);
        }
        assert_eq!(
            rig.bind_in(1, 1, harness).await,
            Err(Failure::OtherProgramInPane),
            "{harness:?}"
        );
        assert!(rig.registrar.services.registry.get(&session(1)).is_none());
        assert!(rig.fake.state().saved.is_empty());
        rig.enqueue(1, direct(1));
        rig.drive(0).await;
        assert!(rig.sent().is_empty());
        rig.stop.cancel();
        rig.worker.await;
    }

    // (ii) Interactive harness is foreground, but a Router-spawned helper calls bind with
    // ancestors = [peer, helper, router_pid, fg_pid] -> ChatNotInPane even when admitted == true.
    for (harness, fg_name) in [
        (Harness::Antigravity, "agy"),
        (Harness::Claude, "claude"),
        (Harness::Codex, "codex"),
        (Harness::Cursor, "cursor"),
    ] {
        let mut rig = Rig::start(
            Arc::new(FakeRex::default()),
            Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH)),
            enabled(),
        );
        {
            let mut s = rig.fake.state();
            s.focused = false;
            s.admitted = true;
            s.name = fg_name.into();
            s.pid = 40;
            s.router_pid = Some(50);
            s.ancestors = Some(vec![70, 60, 50, 40]);
        }
        assert_eq!(
            rig.bind_in(1, 1, harness).await,
            Err(Failure::ChatNotInPane),
            "{harness:?}"
        );
        assert!(rig.registrar.services.registry.get(&session(1)).is_none());
        assert!(rig.fake.state().saved.is_empty());
        rig.enqueue(1, direct(1));
        rig.drive(0).await;
        assert!(rig.sent().is_empty());
        rig.stop.cancel();
        rig.worker.await;
    }

    // (iii) Legitimate interactive chat where router_pid sits ABOVE fg_pid
    // (ancestors = [peer, fg_pid, rex_server, router_pid]) -> binds and nudges cleanly,
    // and still_holds refuses a later Router-spawned helper re-bind.
    {
        let mut rig = Rig::start(
            Arc::new(FakeRex::default()),
            Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH)),
            enabled(),
        );
        {
            let mut s = rig.fake.state();
            s.focused = false;
            s.admitted = true;
            s.name = "codex".into();
            s.pid = 40;
            s.router_pid = Some(20);
            s.ancestors = Some(vec![41, 40, 30, 20]);
        }
        rig.bind_in(1, 1, Harness::Codex).await.unwrap();
        assert!(rig.registrar.services.registry.get(&session(1)).is_some());
        assert_eq!(rig.fake.state().saved.len(), 1);
        // Re-bind from the same legitimate ancestry takes the still_holds fast path.
        rig.fake.state().calls.clear();
        rig.bind_in(1, 1, Harness::Codex).await.unwrap();
        assert_eq!(rig.fake.state().calls, ["ps"]);
        // A Router-spawned helper below router_pid must NOT satisfy still_holds.
        rig.fake.state().router_pid = Some(50);
        rig.fake.state().ancestors = Some(vec![70, 60, 50, 40]);
        assert_eq!(
            rig.bind_in(1, 1, Harness::Codex).await,
            Err(Failure::ChatNotInPane)
        );
        // Restore legitimate ancestry and verify the bound chat still receives its nudge.
        rig.fake.state().router_pid = Some(20);
        rig.fake.state().ancestors = Some(vec![41, 40, 30, 20]);
        rig.enqueue(1, direct(1));
        rig.drive(0).await;
        assert_eq!(rig.sent(), [RexNudgeKind::Inbox]);
        rig.stop.cancel();
        rig.worker.await;
    }

    // (iv) Non-admitted / managed Router helper session -> NotAdmitted, nothing saved or nudged.
    {
        let mut rig = Rig::start(
            Arc::new(FakeRex::default()),
            Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH)),
            enabled(),
        );
        {
            let mut s = rig.fake.state();
            s.focused = false;
            s.admitted = false;
            s.name = "codex".into();
            s.pid = 40;
            s.router_pid = Some(20);
            s.ancestors = Some(vec![41, 40, 30, 20]);
        }
        assert_eq!(
            rig.bind_in(1, 1, Harness::Codex).await,
            Err(Failure::NotAdmitted)
        );
        assert!(rig.registrar.services.registry.get(&session(1)).is_none());
        assert!(rig.fake.state().saved.is_empty());
        rig.enqueue(1, direct(1));
        rig.drive(0).await;
        assert!(rig.sent().is_empty());
        rig.stop.cancel();
        rig.worker.await;
    }
}
