//! V22 (S14-02): the multi-fence release barrier, under each of the four advances. A
//! workspace's epoch or allowance advance cuts that workspace's idle follow (shown to have
//! nothing to send before the advance), a follow whose event is shown held at release before
//! the advance, and prepared replies, a multi-workspace search included even where the revoked
//! workspace had no hit, and leaves another workspace's untouched: its event held at the same
//! barrier is sent. A ticket-wide person or organization advance
//! cuts every workspace read under the old ticket. A ticket renewed concurrently reads on. An
//! advance between a follow's admission and the start of its stream ends it without a new event. An
//! addressed ending prepared before an advance (a gone pin, an item too large, a moved
//! attachment, a deadline, a follow's pending or queued end) is the one refusal after it.

use std::sync::Arc;
use std::time::Duration;

use switchboard_session_calls::{
    AuthorizedSessionEnding, FollowEnd, FollowFrame, FollowStart, InspectRequest, PageRequest,
    PageResponse, PageSelector, ReadContractVersion, SearchRequest, SearchResponse, SearchSelector,
    SessionCallResponse, SessionPosition, SessionReadEnding, SessionTargetError, StartAgainReason,
};
use switchboard_session_payloads::{ItemOrder, SessionEventPayload};
use switchboard_session_ports::{
    FollowFrames, SessionReadPort, TicketAuthorityFloors, VerifiedReadPrincipal,
    test_support::{read_grant, workspace_ticket_reader},
};
use switchboard_session_read_service::{ReadConnection, ReadFollow};
use workspace_ids::{MachineId, PinId, SessionReadAddress, WorkspaceId};

use crate::support::{
    FLOORS, Rig, TestSession, body_of, finished, limit, newest_page, next_within_turns, person,
    text_of, ticket_reader, workspace,
};
use crate::v22_pages_against_live_writer::{follow_from, saved_events_through};

/// Scheduler turns to check that an idle follow is quiet before revocation.
const PROMPT_TURNS: usize = 2_000;

pub(crate) async fn live_follow(
    connection: &ReadConnection,
    reader: &VerifiedReadPrincipal,
    session: &TestSession,
) -> ReadFollow {
    let page = body_of(newest_page(connection, reader, session, 1).await);
    follow_from(
        connection,
        reader,
        session,
        FollowStart::AfterPage {
            history_id: page.history_id,
            as_of: page.as_of,
        },
        1 << 22,
    )
    .await
}

pub(crate) fn refused_end(frame: Option<&FollowFrame>) -> bool {
    matches!(
        frame,
        Some(FollowFrame::End {
            end: FollowEnd::Refused,
            ..
        })
    )
}

fn refused<Body>() -> SessionCallResponse<Body> {
    SessionCallResponse::Ending {
        ending: SessionReadEnding::Refused,
    }
}

const REFUSED_SEARCH: &str = r#"{"kind":"ending","ending":{"kind":"refused"}}"#;

async fn search(
    connection: &ReadConnection,
    reader: &VerifiedReadPrincipal,
    machine_id: MachineId,
    words: &str,
) -> SearchResponse {
    connection
        .search(
            reader,
            SearchRequest {
                side_lease_id: None,
                machine_id,
                selector: SearchSelector::Words {
                    words: words.parse().expect("words"),
                },
                limit: limit(10),
                read_version: ReadContractVersion::SERVED,
            },
        )
        .await
}

/// One of the four values a reply is released under.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Advance {
    WorkspaceAuthEpoch,
    AllowanceGeneration,
    PersonRevision,
    OrganizationRevision,
}

impl Advance {
    fn ticket_wide(self) -> bool {
        matches!(self, Self::PersonRevision | Self::OrganizationRevision)
    }

    /// Moves the value on: for the workspace values, only workspace A's.
    pub(crate) fn apply(self, rig: &Rig, a: &WorkspaceId) {
        match self {
            Self::WorkspaceAuthEpoch => rig.gate.advance_workspace_auth_epoch(&person(2), a, 2),
            Self::AllowanceGeneration => rig.gate.advance_allowance_generation(a, 2),
            Self::PersonRevision => rig
                .gate
                .advance_person_revision(&person(2), FLOORS.person_revision + 1),
            Self::OrganizationRevision => rig
                .gate
                .advance_organization_revision(FLOORS.organization_revision + 1),
        }
    }

    /// The same person's ticket renewed at the advanced value.
    pub(crate) fn renewed(self, a: &WorkspaceId, b: &WorkspaceId) -> VerifiedReadPrincipal {
        let (epoch, allowance) = match self {
            Self::WorkspaceAuthEpoch => (2, 1),
            Self::AllowanceGeneration => (1, 2),
            Self::PersonRevision | Self::OrganizationRevision => (1, 1),
        };
        let floors = match self {
            Self::PersonRevision => TicketAuthorityFloors {
                person_revision: FLOORS.person_revision + 1,
                ..FLOORS
            },
            Self::OrganizationRevision => TicketAuthorityFloors {
                organization_revision: FLOORS.organization_revision + 1,
                ..FLOORS
            },
            Self::WorkspaceAuthEpoch | Self::AllowanceGeneration => FLOORS,
        };
        workspace_ticket_reader(
            person(2),
            floors,
            vec![
                read_grant(a.clone(), epoch, allowance),
                read_grant(b.clone(), 1, 1),
            ],
        )
        .expect("mint")
    }
}

/// Takes a follow's next frame on its own task, so the frame can wait at the release barrier
/// while the test moves on; the follow comes back with it.
pub(crate) fn spawn_next_frame(
    mut follow: ReadFollow,
) -> tokio::task::JoinHandle<(Option<FollowFrame>, ReadFollow)> {
    tokio::spawn(async move {
        let frame = follow.next_frame().await;
        (frame, follow)
    })
}

/// The saved event number and item text a frame carries, if it is a saved event.
fn saved_event(frame: Option<&FollowFrame>) -> Option<(u64, String)> {
    match frame {
        Some(FollowFrame::Event {
            position: SessionPosition::SavedHistory { event, .. },
            record,
            ..
        }) => {
            let SessionEventPayload::Item { item } = &record.payload else {
                return None;
            };
            Some((event.get(), text_of(item).to_owned()))
        }
        _ => None,
    }
}

async fn release_barrier_matrix(advance: Advance) {
    let rig = Rig::open().await;
    let (a, b) = (workspace(1), workspace(2));
    let old = ticket_reader(person(2), &[&a, &b]);
    let renewed = advance.renewed(&a, &b);
    let quiet_a = rig.add_session("quiet-a", Some(&a), true).await;
    let in_a = rig.add_session("in-a", Some(&a), true).await;
    let in_b = rig.add_session("in-b", Some(&b), true).await;
    rig.save(&quiet_a, finished("q1", 1, "nothing after this"))
        .await;
    rig.save(&in_a, finished("a1", 1, "dunlin in a")).await;
    rig.save(&in_b, finished("b1", 1, "dunlin in b")).await;
    rig.save(&in_b, finished("b2", 2, "plover only in b")).await;
    let connection = Arc::new(rig.connect());
    // The idle follow is on a session nothing is saved to after it joins: it has no frame
    // queued or waiting when the advance lands.
    let mut idle_a = live_follow(&connection, &old, &quiet_a).await;
    let queued_a = live_follow(&connection, &old, &in_a).await;
    let follow_b = live_follow(&connection, &old, &in_b).await;
    let queued_a_event = rig.save(&in_a, finished("a2", 2, "queued a")).await;
    let queued_b_event = rig.save(&in_b, finished("b3", 3, "queued b")).await;
    let idle_before = next_within_turns(&mut idle_a, PROMPT_TURNS).await;
    assert_eq!(
        idle_before, None,
        "{advance:?}: the idle A follow has nothing to send before the advance"
    );

    // Every reply below is prepared before the advance and waits at the barrier.
    let held = rig.gate.release_hold().hold().await;
    let spawn_page = |reader: &VerifiedReadPrincipal, session: &TestSession| {
        let (connection, reader, session) =
            (Arc::clone(&connection), reader.clone(), session.clone());
        tokio::spawn(async move { newest_page(&connection, &reader, &session, 5).await })
    };
    let spawn_search = |reader: &VerifiedReadPrincipal, words: &'static str| {
        let (connection, reader, machine) =
            (Arc::clone(&connection), reader.clone(), rig.machine_id());
        tokio::spawn(async move { search(&connection, &reader, machine, words).await })
    };
    let old_page_a = spawn_page(&old, &in_a);
    let old_page_b = spawn_page(&old, &in_b);
    let old_search_both = spawn_search(&old, "dunlin");
    let old_search_b_only = spawn_search(&old, "plover");
    let renewed_page_a = spawn_page(&renewed, &in_a);
    let renewed_search = spawn_search(&renewed, "plover");
    // Each follow takes its queued saved event off its queue and offers it for release: the
    // frame is prepared and held at the barrier. Eight waiters are the six replies above and
    // these two frames; the idle follow is not asked for a frame here.
    let queued_a_next = spawn_next_frame(queued_a);
    let follow_b_next = spawn_next_frame(follow_b);
    rig.gate.release_hold().until_waiting(8).await;
    advance.apply(&rig, &a);
    drop(held);

    assert_eq!(
        old_page_a.await.expect("task"),
        refused(),
        "{advance:?}: prepared A page"
    );
    let page_b = old_page_b.await.expect("task");
    if advance.ticket_wide() {
        assert_eq!(
            page_b,
            refused(),
            "{advance:?}: prepared B page under the old ticket"
        );
    } else {
        assert!(
            matches!(page_b, SessionCallResponse::Ok { .. }),
            "{advance:?}: B is untouched"
        );
    }
    for (what, reply) in [
        (
            "search with hits in A and B",
            old_search_both.await.expect("task"),
        ),
        (
            "search where A had no hit",
            old_search_b_only.await.expect("task"),
        ),
    ] {
        assert_eq!(
            serde_json::to_string(&reply).expect("encode"),
            REFUSED_SEARCH,
            "{advance:?}: a {what} queried A, so no hit, count or truncation is released"
        );
    }
    assert!(
        matches!(
            renewed_page_a.await.expect("task"),
            SessionCallResponse::Ok { .. }
        ),
        "{advance:?}: the ticket renewed meanwhile reads on"
    );
    assert!(
        matches!(renewed_search.await.expect("task"), SearchResponse::Ok { body } if body.hits.len() == 1),
        "{advance:?}: the renewed search is answered"
    );

    let idle = idle_a.next_frame().await;
    assert!(
        refused_end(idle.as_ref()),
        "{advance:?}: idle A ends without a new event: {idle:?}"
    );
    assert_eq!(idle_a.next_frame().await, None, "nothing follows its end");

    let (queued, mut queued_a) = queued_a_next.await.expect("task");
    assert!(
        refused_end(queued.as_ref()),
        "{advance:?}: queued A event {queued_a_event}, held at release, is not sent: {queued:?}"
    );
    assert_eq!(
        queued_a.next_frame().await,
        None,
        "{advance:?}: the held A event never comes after the end"
    );

    let (b_frame, mut follow_b) = follow_b_next.await.expect("task");
    if advance.ticket_wide() {
        assert!(
            refused_end(b_frame.as_ref()),
            "{advance:?}: B's held event is cut too: {b_frame:?}"
        );
        assert_eq!(follow_b.next_frame().await, None);
    } else {
        assert_eq!(
            saved_event(b_frame.as_ref()),
            Some((queued_b_event, "queued b".to_owned())),
            "{advance:?}: B's event, held at the same barrier, is sent"
        );
        let later_b = rig.save(&in_b, finished("b4", 4, "still flowing")).await;
        assert_eq!(
            saved_events_through(&mut follow_b, later_b).await,
            vec![(later_b, "still flowing".to_owned())],
            "{advance:?}: the same person's B follow is uninterrupted"
        );
    }
    assert_eq!(
        newest_page(&rig.connect(), &old, &in_a, 5).await,
        refused(),
        "{advance:?}: a new request under the stale ticket is refused"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_workspace_auth_epoch_advance_cuts_only_that_workspace() {
    release_barrier_matrix(Advance::WorkspaceAuthEpoch).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_allowance_generation_advance_cuts_only_that_workspace() {
    release_barrier_matrix(Advance::AllowanceGeneration).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_person_revision_advance_cuts_every_workspace_on_the_old_ticket() {
    release_barrier_matrix(Advance::PersonRevision).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_organization_revision_advance_cuts_every_workspace_on_the_old_ticket() {
    release_barrier_matrix(Advance::OrganizationRevision).await;
}

#[path = "v22_addressed_endings.rs"]
mod addressed_endings;

#[tokio::test]
async fn each_session_change_wakes_the_map_directory_subscriber() {
    use switchboard_session_read_service::ReadSessionDirectory;

    let directory = crate::support::MapDirectory::default();
    let signals = directory.signals.get_or_init(Default::default);
    let mut changes = directory.binding_changes().await.expect("subscribed");
    for _ in 0..2 {
        signals.notify_session_change();
        tokio::select! {
            biased;
            result = changes.changed() => result.expect("live signals"),
            () = std::future::ready(()) => panic!("session change was filtered out"),
        }
    }
}

#[tokio::test]
async fn read_scope_alone_cuts_an_idle_follow() {
    let rig = Rig::open().await;
    let workspace = workspace(1);
    let reader = ticket_reader(person(2), &[&workspace]);
    let session = rig.add_session("quiet", Some(&workspace), true).await;
    rig.save(&session, finished("q1", 1, "last event")).await;
    let signals = rig.directory.signals.get_or_init(Default::default);
    let connection = rig.connect();
    let mut idle = live_follow(&connection, &reader, &session).await;
    let advances = rig.gate.advances();
    assert_eq!(next_within_turns(&mut idle, PROMPT_TURNS).await, None);
    assert_eq!(signals.read_scope.receiver_count(), 1);

    rig.directory.move_attachment(&session.address.session_id);
    assert_eq!(next_within_turns(&mut idle, PROMPT_TURNS).await, None);
    signals.read_scope.send_replace(1);
    let end = idle.next_frame().await;
    assert!(
        refused_end(end.as_ref()),
        "idle follow must refuse on scope loss: {end:?}"
    );
    assert_eq!(idle.next_frame().await, None);
    assert_eq!(signals.session_revision(), 0);
    assert_eq!(*signals.credentials.borrow(), 0);
    assert!(!advances.has_changed().expect("live gate"));
}

#[tokio::test]
async fn a_follows_pending_or_queued_ending_after_an_advance_is_refused() {
    let rig = Rig::open().await;
    let (a, b) = (workspace(1), workspace(2));
    let reader = ticket_reader(person(2), &[&a, &b]);
    let in_a = rig.add_session("in-a", Some(&a), true).await;
    let in_b = rig.add_session("in-b", Some(&b), true).await;
    rig.save(&in_a, finished("a1", 1, "one")).await;
    rig.save(&in_b, finished("b1", 1, "one")).await;
    let connection = rig.connect();
    let follows = |session: &TestSession| {
        let (connection, reader, session) = (&connection, &reader, session.clone());
        async move {
            let page = body_of(newest_page(connection, reader, &session, 1).await);
            // A position past the head: ended before the stream starts, pending.
            let ahead = follow_from(
                connection,
                reader,
                &session,
                FollowStart::AfterPage {
                    history_id: page.history_id.clone(),
                    as_of: 99_u64.into(),
                },
                1 << 22,
            )
            .await;
            // A one-byte budget: the next saved event cuts the reader off, queued.
            let cut_off = follow_from(
                connection,
                reader,
                &session,
                FollowStart::AfterPage {
                    history_id: page.history_id,
                    as_of: page.as_of,
                },
                1,
            )
            .await;
            (ahead, cut_off)
        }
    };
    let (mut ahead_a, cut_off_a) = follows(&in_a).await;
    let (mut ahead_b, cut_off_b) = follows(&in_b).await;
    rig.save(&in_a, finished("a2", 2, "too big for one byte"))
        .await;
    rig.save(&in_b, finished("b2", 2, "too big for one byte"))
        .await;

    // With A and B both still authorized, each cut-off follow takes its queued ending and
    // offers it for release. A one-byte follow joined at its head has no replay and no open
    // text, so the first thing either can offer is that cut-off end frame.
    let held = rig.gate.release_hold().hold().await;
    let cut_off_a = spawn_next_frame(cut_off_a);
    let cut_off_b = spawn_next_frame(cut_off_b);
    // Both addressed cut-offs are held at the barrier before A's advance. Within a bounded
    // number of scheduler turns (no clock is read), each consumer is either held there or has
    // answered: one that answered bypassed the release check, and one that is neither stalled
    // before release. Either fails here instead of hanging.
    const BARRIER_TURNS: usize = 1_000;
    let mut held_and_answered = (0, 0);
    for _ in 0..BARRIER_TURNS {
        let waiting = rig.gate.release_hold().waiting();
        let answered = [&cut_off_a, &cut_off_b]
            .into_iter()
            .filter(|consumer| consumer.is_finished())
            .count();
        held_and_answered = (waiting, answered);
        if waiting + answered >= 2 {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert_eq!(
        held_and_answered,
        (2, 0),
        "(held at the release barrier, answered) after at most {BARRIER_TURNS} turns: both \
         queued cut-off endings wait at the barrier before the advance"
    );
    rig.gate.advance_workspace_auth_epoch(&person(2), &a, 2);
    drop(held);

    let (end, mut cut_off_a) = cut_off_a.await.expect("consumer");
    assert!(
        refused_end(end.as_ref()),
        "A's queued cut-off, held at release across A's advance, is the one refusal: {end:?}"
    );
    assert_eq!(
        cut_off_a.next_frame().await,
        None,
        "A's addressed cut-off never comes after its end"
    );
    let end = ahead_a.next_frame().await;
    assert!(
        refused_end(end.as_ref()),
        "A's pending ending, taken after A's advance, is the one refusal: {end:?}"
    );
    let end = ahead_b.next_frame().await;
    assert!(
        matches!(
            &end,
            Some(FollowFrame::End {
                end: FollowEnd::Ended {
                    ending: AuthorizedSessionEnding::StartAgain {
                        reason: StartAgainReason::PositionUnknown,
                        ..
                    },
                    ..
                },
                ..
            })
        ),
        "B's pending ending is sent: {end:?}"
    );
    let (end, _cut_off_b) = cut_off_b.await.expect("consumer");
    assert!(
        matches!(
            &end,
            Some(FollowFrame::End {
                end: FollowEnd::Ended {
                    ending: AuthorizedSessionEnding::CancelledOrTimedOut { .. },
                    ..
                },
                ..
            })
        ),
        "B's queued cut-off, held at the same barrier, is sent: {end:?}"
    );
}

#[tokio::test]
async fn an_advance_between_a_follows_admission_and_its_stream_ends_it_at_once() {
    let rig = Rig::open().await;
    let (a, b) = (workspace(1), workspace(2));
    let reader = ticket_reader(person(2), &[&a, &b]);
    let in_a = rig.add_session("in-a", Some(&a), true).await;
    let in_b = rig.add_session("in-b", Some(&b), true).await;
    rig.save(&in_a, finished("a1", 1, "one")).await;
    rig.save(&in_b, finished("b1", 1, "one")).await;
    let connection = Arc::new(rig.connect());
    let mut control_b = live_follow(&connection, &reader, &in_b).await;
    let page = body_of(newest_page(&connection, &reader, &in_a, 1).await);

    // The A follow is admitted and joined to the writer, then held before its stream starts.
    let held = rig.gate.follow_join_hold().hold().await;
    let follow_a = {
        let (connection, reader, session) = (Arc::clone(&connection), reader.clone(), in_a.clone());
        tokio::spawn(async move {
            follow_from(
                &connection,
                &reader,
                &session,
                FollowStart::AfterPage {
                    history_id: page.history_id,
                    as_of: page.as_of,
                },
                1 << 22,
            )
            .await
        })
    };
    rig.gate.follow_join_hold().until_waiting(1).await;
    rig.gate.advance_workspace_auth_epoch(&person(2), &a, 2);
    drop(held);
    let mut follow_a = follow_a.await.expect("task");

    let first = follow_a.next_frame().await;
    assert!(
        refused_end(first.as_ref()),
        "an idle follow revoked before its stream started ends without a new event: {first:?}"
    );
    let later_b = rig.save(&in_b, finished("b2", 2, "control")).await;
    assert_eq!(
        saved_events_through(&mut control_b, later_b).await,
        vec![(later_b, "control".to_owned())],
        "the still-authorized B reader stays open"
    );
}
