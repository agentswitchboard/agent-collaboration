//! R60, R70: a request id is admitted at most once for its sender and content; a repeat gets the
//! saved answer and calls nothing; a reused id with other content or another sender is refused;
//! an expired request is refused and recorded; and anyone who may not drive or see the session
//! gets the one generic refusal with nothing written to its log.

use switchboard_session_calls::{
    CommandEnding, CommandResponse, RequestStanding, RequestStatusOutcome,
};
use switchboard_session_payloads::CommandRefusalCode;
use workspace_ids::SessionReadAddress;

use crate::support::command_rig::{
    Rig, auto, driver, local_owner, person, queue, reader, workspace,
};

#[tokio::test]
async fn a_repeat_with_the_same_content_gets_the_saved_answer_and_calls_the_agent_once() {
    let rig = Rig::open().await;
    let shared = workspace(1);
    let session = rig.add_session("repeat", Some(&shared)).await;
    let sender = driver(person(1), &shared);
    let id = rig.new_request_id();
    let request = rig.command(&session, &id, auto("first words"));

    let first = rig.ending(&sender, request.clone()).await;
    let events_after_first = rig.event_rows().await;
    let again = rig.ending(&sender, request).await;

    assert!(matches!(first, CommandEnding::Started { .. }), "{first:?}");
    assert_eq!(again, first, "the saved answer to the first decision");
    assert_eq!(
        rig.agent.prompt_calls_for(&id),
        1,
        "the agent heard it once"
    );
    assert_eq!(
        rig.event_rows().await,
        events_after_first,
        "nothing admitted again"
    );
}

#[tokio::test]
async fn a_reused_id_with_other_content_or_from_another_sender_is_refused_and_calls_nothing() {
    let rig = Rig::open().await;
    let shared = workspace(1);
    let session = rig.add_session("conflict", Some(&shared)).await;
    let sender = driver(person(1), &shared);
    let other_sender = driver(person(2), &shared);
    let id = rig.new_request_id();
    rig.agent.begin_turn("turn-running".parse().expect("turn"));
    let queued = rig
        .ending(&sender, rig.command(&session, &id, queue("kept")))
        .await;
    assert!(matches!(queued, CommandEnding::Queued { .. }), "{queued:?}");

    let other_content = rig
        .ending(&sender, rig.command(&session, &id, queue("changed")))
        .await;
    let other_person = rig
        .ending(&other_sender, rig.command(&session, &id, queue("kept")))
        .await;

    for answer in [other_content, other_person] {
        assert!(
            matches!(
                answer,
                CommandEnding::Refused {
                    reason: CommandRefusalCode::RequestIdConflict,
                    event_number: None,
                    ..
                }
            ),
            "{answer:?}"
        );
    }
    assert_eq!(rig.agent.call_count(), 0);
    assert_eq!(
        rig.waiting(&session).await.len(),
        1,
        "the first stays queued alone"
    );
}

#[tokio::test]
async fn an_expired_request_is_refused_and_recorded_and_never_acts() {
    let rig = Rig::open().await;
    let shared = workspace(1);
    let session = rig.add_session("expired", Some(&shared)).await;
    let sender = driver(person(1), &shared);
    let id = rig.new_request_id();
    let mut request = rig.command(&session, &id, auto("too late"));
    request.expires_at_ms = rig.now_ms();

    let answer = rig.ending(&sender, request).await;
    let status = rig.outcome(&sender, &session, &id).await;

    let CommandEnding::Refused {
        reason: CommandRefusalCode::RequestExpired,
        event_number: Some(recorded),
        ..
    } = answer
    else {
        panic!("expected a recorded expiry refusal, got {answer:?}");
    };
    assert_eq!(
        status,
        RequestStatusOutcome::OnRecord {
            waiting_reason: None,
            event_number: recorded,
            standing: RequestStanding::Refused,
            refusal: Some(CommandRefusalCode::RequestExpired),
        }
    );
    assert_eq!(rig.agent.call_count(), 0);
}

#[tokio::test]
async fn anyone_who_may_not_drive_or_see_the_session_gets_the_one_refusal_and_writes_nothing() {
    let rig = Rig::open().await;
    let shared = workspace(1);
    let session = rig.add_session("guarded", Some(&shared)).await;
    let unbound = rig.add_session("unbound", None).await;
    let before = rig.event_rows().await;
    let stranger = driver(person(9), &workspace(7));
    let follower = reader(person(2), &shared);
    let owner = local_owner(person(1));
    let moved = SessionReadAddress {
        attachment_generation: session
            .address
            .attachment_generation
            .next()
            .expect("next generation"),
        ..session.address.clone()
    };
    let mut moved_request = rig.command(&session, &rig.new_request_id(), auto("moved"));
    moved_request.address = moved;

    let answers = [
        rig.submit(
            &stranger,
            rig.command(&session, &rig.new_request_id(), auto("hi")),
        )
        .await,
        rig.submit(
            &follower,
            rig.command(&session, &rig.new_request_id(), auto("hi")),
        )
        .await,
        rig.submit(
            &owner,
            rig.command(&session, &rig.new_request_id(), auto("hi")),
        )
        .await,
        rig.submit(
            &driver(person(1), &shared),
            rig.command(&unbound, &rig.new_request_id(), auto("hi")),
        )
        .await,
        rig.submit(&driver(person(1), &shared), moved_request).await,
    ];

    for answer in answers {
        assert_eq!(answer, CommandResponse::Refused);
    }
    assert_eq!(
        rig.event_rows().await,
        before,
        "no row written for any of them"
    );
    assert_eq!(rig.agent.call_count(), 0);
    let owned = rig
        .ending(
            &owner,
            rig.command(&unbound, &rig.new_request_id(), auto("mine")),
        )
        .await;
    assert!(
        matches!(owned, CommandEnding::Started { .. }),
        "the local owner drives an unbound session: {owned:?}"
    );
}
