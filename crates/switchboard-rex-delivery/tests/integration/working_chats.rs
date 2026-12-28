//! Who may be typed to, and when: a chat that rests, in its own pane, and no other.
use super::{Rig, direct, notice, session};
use switchboard_rex_delivery::{
    binding_registry::RexChatState,
    domain::{
        ComposerState, OpenChat, RexInteractiveHarness as Harness, RexKeys, RexNudgeKind,
        RexNudgeOutcome, RexSkipReason as Skip, RexUnavailableReason as Failure,
    },
    registrar::RexBindRequest,
};

fn state(rig: &Rig, chat: u16) -> RexChatState {
    let chats = rig.registrar.services.registry.report();
    let found = chats.into_iter().find(|(found, _)| *found == session(chat));
    found.unwrap().1.state
}
fn last_try(rig: &Rig, chat: u16) -> RexNudgeOutcome {
    let chats = rig.registrar.services.registry.report();
    let found = chats.into_iter().find(|(found, _)| *found == session(chat));
    found.unwrap().1.last_try.unwrap().outcome
}
fn is_bound(rig: &Rig, chat: u16) -> bool {
    matches!(state(rig, chat), RexChatState::Bound(_))
}

#[tokio::test]
async fn what_waits_for_a_working_chat_is_told_when_its_turn_ends_and_not_before() {
    let mut rig = Rig::new(false).await;
    rig.fake.state().focused = false;
    rig.fake.state().status = "working".into();
    rig.enqueue(1, notice(1));
    // Custody offers waiting mail at every minute; an approval is offered once.
    for _ in 0..50 {
        rig.enqueue(1, direct(1));
        rig.drive(60).await;
        assert_eq!(last_try(&rig, 1), Skip::ProgramWorking.into());
    }
    let calls = rig.fake.state().calls.clone();
    let looks = calls.iter().filter(|call| **call == "status").count();
    assert!(looks <= 101, "it looks at most twice a minute");
    assert!(rig.sent().is_empty());
    rig.fake.state().status = "done".into();
    rig.drive(60).await;
    assert_eq!(rig.sent(), [RexNudgeKind::Approval]);
    rig.enqueue(1, direct(1));
    rig.drive(60).await;
    assert_eq!(rig.sent(), [RexNudgeKind::Approval, RexNudgeKind::Inbox]);
}

#[tokio::test]
async fn a_new_chat_in_a_pane_takes_the_place_of_the_earlier_one() {
    let mut rig = Rig::new(false).await;
    rig.fake.state().focused = false;
    rig.bind_in(2, 1, Harness::Codex).await.unwrap();
    assert!(is_bound(&rig, 2));
    let RexChatState::NotBound(reason) = state(&rig, 1) else {
        panic!("two chats in one pane")
    };
    assert_eq!(reason, Skip::OtherChatOpen.into());
    assert_eq!(rig.fake.state().saved.len(), 1);
    rig.enqueue(1, direct(1));
    rig.drive(0).await;
    assert!(rig.sent().is_empty());
}

#[tokio::test]
async fn a_chat_leaves_its_pane_only_when_that_run_has_ended_or_shows_another_chat() {
    let rig = Rig::new(false).await;
    let elsewhere = async || {
        rig.fake.state().pid = 77;
        let bound = rig.bind_in(1, 2, Harness::Codex).await;
        rig.fake.state().pid = 40;
        bound
    };
    assert_eq!(elsewhere().await, Err(Failure::OpenInAnotherPane));
    let RexChatState::Bound(binding) = state(&rig, 1) else {
        panic!("lost its pane")
    };
    assert_eq!(binding.harness_pid, 40);
    // Process 40 is another one now.
    rig.fake.state().started = Some(99_999);
    assert_eq!(elsewhere().await, Ok(()));
    let RexChatState::Bound(binding) = state(&rig, 1) else {
        panic!("not bound")
    };
    assert_eq!(binding.harness_pid, 77);
}

#[tokio::test]
async fn a_chat_that_the_pane_does_not_show_is_neither_bound_nor_told() {
    let mut rig = Rig::new(false).await;
    rig.fake.state().focused = false;
    rig.fake.state().name = "claude".into();
    rig.fake.state().open_chat = OpenChat::Is(session(3).session_id);
    let bind = async |rig: &Rig, chat| rig.bind_in(chat, 3, Harness::Claude).await;
    assert_eq!(bind(&rig, 2).await, Err(Failure::OtherChatOpen));
    bind(&rig, 3).await.unwrap();
    rig.fake.state().open_chat = OpenChat::NoAnswer;
    rig.enqueue(3, direct(1));
    rig.drive(0).await;
    assert_eq!(last_try(&rig, 3), Skip::OpenChatUnknown.into());
    assert!(is_bound(&rig, 3));

    // `/clear`: the same run shows chat 4. It is not admitted yet, so the pane stays chat 3's.
    rig.fake.state().open_chat = OpenChat::Is(session(4).session_id);
    let bound_after = async |rig: &mut Rig, only: Option<u16>| {
        rig.fake.state().admitted_only = only.map(session);
        rig.enqueue(3, direct(1));
        rig.drive(0).await;
        assert!(rig.sent().is_empty());
    };
    bound_after(&mut rig, Some(3)).await;
    assert_eq!(last_try(&rig, 3), Skip::OtherChatOpen.into());
    assert!(is_bound(&rig, 3));
    bound_after(&mut rig, None).await;
    assert!(is_bound(&rig, 4) && !is_bound(&rig, 3));
    rig.enqueue(4, direct(2));
    rig.drive(0).await;
    assert_eq!(rig.sent(), [RexNudgeKind::Inbox]);
}

#[tokio::test]
async fn cursor_gets_its_enter_after_a_second_look_at_everything() {
    let kind = RexNudgeKind::Inbox;
    let line = (RexKeys::Line(kind), ComposerState::Empty);
    for change in ["", "working", "terminal", "program", "chat", "draft"] {
        let mut rig = Rig::new(false).await;
        rig.fake.state().focused = false;
        rig.fake.state().name = "cursor".into();
        // Cursor reports no status.
        rig.fake.state().status = String::new();
        rig.bind_in(2, 2, Harness::Cursor).await.unwrap();
        let first = rig.fake.clone();
        rig.fake.state().after_line = Some(Box::new(move || {
            let mut rex = first.state();
            match change {
                "working" => rex.composer = ComposerState::ProgramWorking,
                "terminal" => rex.cooked = true,
                "program" => rex.pid = 41,
                "chat" => rex.open_chat = OpenChat::Is("other".parse().unwrap()),
                "draft" => rex.composer = ComposerState::NonEmpty,
                _ => {}
            }
        }));
        rig.enqueue(2, direct(1));
        rig.drive(0).await;
        let typed = rig.fake.state().typed_over.clone();
        if change.is_empty() {
            let enter = (RexKeys::Enter, ComposerState::HoldsOurLine(kind));
            assert_eq!(typed, [line, enter]);
            assert_eq!(rig.sent(), [kind]);
        } else {
            assert_eq!(typed, [line], "{change}");
            assert_eq!(
                last_try(&rig, 2),
                Failure::LineLeftUnsent.into(),
                "{change}"
            );
        }
    }
}

#[tokio::test]
async fn cursor_gets_no_enter_when_its_owner_came_to_the_pane_after_our_line() {
    let kind = RexNudgeKind::Inbox;
    let mut rig = Rig::new(false).await;
    rig.fake.state().focused = false;
    rig.fake.state().name = "cursor".into();
    rig.fake.state().status = String::new();
    rig.bind_in(2, 1, Harness::Cursor).await.unwrap();
    let owner = rig.fake.clone();
    rig.fake.state().after_line = Some(Box::new(move || owner.state().focused = true));
    rig.enqueue(2, direct(1));
    rig.drive(0).await;
    let line = (RexKeys::Line(kind), ComposerState::Empty);
    assert_eq!(rig.fake.state().typed_over, [line]);
    assert_eq!(last_try(&rig, 2), Failure::LineLeftUnsent.into());
    // The next try finds our line in a pane that somebody looks at, and waits for the quiet time.
    rig.enqueue(2, direct(1));
    rig.drive(0).await;
    rig.drive(4).await;
    assert_eq!(rig.fake.state().typed_over, [line]);
    rig.drive(1).await;
    let enter = (RexKeys::Enter, ComposerState::HoldsOurLine(kind));
    assert_eq!(rig.fake.state().typed_over, [line, enter]);
    assert_eq!(rig.sent(), [kind]);
}

#[tokio::test]
async fn a_pane_of_another_server_is_another_pane() {
    let rig = Rig::new(false).await;
    let other = RexBindRequest {
        session: session(2),
        harness: Harness::Codex,
        server: "unix:///private/other.sock",
        block: &format!("block:{}", super::id(1)),
        peer_uid: 501,
        peer_pid: 41,
    };
    rig.registrar.bind(other).await.unwrap();
    assert!(is_bound(&rig, 1) && is_bound(&rig, 2));
    assert_eq!(rig.fake.state().saved.len(), 2);
}
