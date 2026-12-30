//! `mac-cutover/DEL-15`: the guarded read port a network server hands replies over through.
//! Each prepared reply carries the barrier of the exact authority it was admitted under (the
//! queried workspaces only), so the hand-over and the revocation check are one operation: an
//! advance after preparation refuses the hand-over and the reply's refusal goes instead, an
//! advance in workspace A leaves workspace B's replies to go, a ticket-wide advance cuts both,
//! and the hand-over runs while the gate's lock is held, so no advance can land inside it.

use switchboard_session_calls::{
    FollowEnd, FollowFrame, InspectRequest, PageRequest, PageSelector, ReadContractVersion,
    SearchRequest, SearchResponse, SearchSelector, SessionCallResponse, SessionReadEnding,
};
use switchboard_session_ports::VerifiedReadPrincipal;
use switchboard_session_ports::{
    GuardedFollowFrames, GuardedReply, GuardedSessionReadPort, ReleaseGuard,
};
use switchboard_session_read_service::ReadConnection;
use workspace_ids::WorkspaceId;

use crate::support::{FLOORS, Rig, TestSession, finished, limit, person, ticket_reader, workspace};
use crate::v22_revocation::live_follow;

/// What a server sent for one prepared reply.
#[derive(Debug, Eq, PartialEq)]
enum Sent<Reply> {
    /// The reply itself, handed over while its authority held.
    Reply(Reply),
    /// The barrier refused; the reply's refusal went instead.
    Refusal(Reply),
}

/// Hands one prepared reply over the way a server does: an unfenced reply as it is, a fenced
/// one only through its barrier, and the refusal in its place when the barrier refuses.
async fn send<Reply: Send>(guarded: GuardedReply<Reply>) -> Sent<Reply> {
    let (reply, guard) = guarded.into_parts();
    match guard {
        ReleaseGuard::Unfenced => Sent::Reply(reply),
        ReleaseGuard::Fenced { barrier, refusal } => {
            let mut slot = None;
            let slot_ref = &mut slot;
            match barrier
                .hand_over(Box::new(move || *slot_ref = Some(reply)))
                .await
            {
                Ok(()) => Sent::Reply(slot.expect("delivered")),
                Err(_) => {
                    assert!(slot.is_none(), "a refused hand-over must not deliver");
                    Sent::Refusal(refusal)
                }
            }
        }
    }
}

fn page_request(session: &TestSession) -> PageRequest {
    PageRequest {
        side_lease_id: None,
        address: session.address.clone(),
        selector: PageSelector::Newest,
        limit: limit(5),
        max_bytes: limit(1 << 20),
        read_version: ReadContractVersion::SERVED,
    }
}

fn search_request(rig: &Rig) -> SearchRequest {
    SearchRequest {
        side_lease_id: None,
        machine_id: rig.machine_id(),
        selector: SearchSelector::Words {
            words: "dunlin".parse().expect("words"),
        },
        limit: limit(10),
        read_version: ReadContractVersion::SERVED,
    }
}

fn refused<Body>() -> SessionCallResponse<Body> {
    SessionCallResponse::Ending {
        ending: SessionReadEnding::Refused,
    }
}

/// One of the four values a reply is released under; the workspace ones advance only A's.
#[derive(Clone, Copy, Debug)]
enum Advance {
    WorkspaceAuthEpoch,
    AllowanceGeneration,
    PersonRevision,
    OrganizationRevision,
}

impl Advance {
    const ALL: [Self; 4] = [
        Self::WorkspaceAuthEpoch,
        Self::AllowanceGeneration,
        Self::PersonRevision,
        Self::OrganizationRevision,
    ];

    fn ticket_wide(self) -> bool {
        matches!(self, Self::PersonRevision | Self::OrganizationRevision)
    }

    fn apply(self, rig: &Rig, a: &WorkspaceId) {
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
}

struct Prepared {
    page_a: GuardedReply<switchboard_session_calls::PageResponse>,
    page_b: GuardedReply<switchboard_session_calls::PageResponse>,
    search: GuardedReply<SearchResponse>,
    frame_a: GuardedReply<FollowFrame>,
    frame_b: GuardedReply<FollowFrame>,
}

async fn prepare(
    rig: &Rig,
    connection: &ReadConnection,
    reader: &VerifiedReadPrincipal,
    in_a: &TestSession,
    in_b: &TestSession,
) -> Prepared {
    let mut follow_a = live_follow(connection, reader, in_a).await;
    let mut follow_b = live_follow(connection, reader, in_b).await;
    rig.save(in_a, finished("a2", 2, "live dunlin a")).await;
    rig.save(in_b, finished("b2", 2, "live dunlin b")).await;
    Prepared {
        page_a: connection.page_guarded(reader, page_request(in_a)).await,
        page_b: connection.page_guarded(reader, page_request(in_b)).await,
        search: connection.search_guarded(reader, search_request(rig)).await,
        frame_a: follow_a.next_guarded_frame().await.expect("a frame in A"),
        frame_b: follow_b.next_guarded_frame().await.expect("a frame in B"),
    }
}

/// Plan cases (a) and (b): replies prepared before an advance and handed over after it. A
/// workspace advance in A refuses A's page and frame and the search that queried A, and
/// leaves B's page and frame to go; a ticket-wide advance refuses all of them.
#[tokio::test]
async fn an_advance_after_preparation_refuses_exactly_the_hand_overs_it_cuts() {
    for advance in Advance::ALL {
        let rig = Rig::open().await;
        let (a, b) = (workspace(1), workspace(2));
        let reader = ticket_reader(person(2), &[&a, &b]);
        let in_a = rig.add_session("in-a", Some(&a), true).await;
        let in_b = rig.add_session("in-b", Some(&b), true).await;
        rig.save(&in_a, finished("a1", 1, "dunlin in a")).await;
        rig.save(&in_b, finished("b1", 1, "dunlin in b")).await;
        let connection = rig.connect();
        let prepared = prepare(&rig, &connection, &reader, &in_a, &in_b).await;
        for guarded in [prepared.page_a.reply(), prepared.page_b.reply()] {
            assert!(
                matches!(guarded, SessionCallResponse::Ok { .. }),
                "{advance:?}: the page was answered before the advance"
            );
        }

        advance.apply(&rig, &a);

        let page_a = send(prepared.page_a).await;
        assert_eq!(page_a, Sent::Refusal(refused()), "{advance:?}: page in A");
        assert!(
            matches!(
                send(prepared.search).await,
                Sent::Refusal(SearchResponse::Ending { .. })
            ),
            "{advance:?}: the search queried A"
        );
        let frame_a = send(prepared.frame_a).await;
        assert!(
            matches!(
                frame_a,
                Sent::Refusal(FollowFrame::End {
                    end: FollowEnd::Refused,
                    ..
                })
            ),
            "{advance:?}: frame in A: {frame_a:?}"
        );
        let (page_b, frame_b) = (send(prepared.page_b).await, send(prepared.frame_b).await);
        if advance.ticket_wide() {
            assert_eq!(page_b, Sent::Refusal(refused()), "{advance:?}: page in B");
            assert!(
                matches!(frame_b, Sent::Refusal(_)),
                "{advance:?}: frame in B"
            );
        } else {
            assert!(
                matches!(page_b, Sent::Reply(SessionCallResponse::Ok { .. })),
                "{advance:?}: B is untouched: {page_b:?}"
            );
            assert!(
                matches!(frame_b, Sent::Reply(FollowFrame::Event { .. })),
                "{advance:?}: B's frame goes: {frame_b:?}"
            );
        }
    }
}

/// A refused frame's refusal is the end frame at the refused frame's own ordinal.
#[tokio::test]
async fn a_refused_frame_is_replaced_by_a_refused_end_at_its_own_ordinal() {
    let rig = Rig::open().await;
    let a = workspace(1);
    let reader = ticket_reader(person(2), &[&a]);
    let in_a = rig.add_session("in-a", Some(&a), true).await;
    rig.save(&in_a, finished("a1", 1, "first")).await;
    let connection = rig.connect();
    let mut follow = live_follow(&connection, &reader, &in_a).await;
    rig.save(&in_a, finished("a2", 2, "second")).await;
    let guarded = follow.next_guarded_frame().await.expect("a frame");
    let FollowFrame::Event { ordinal, .. } = guarded.reply() else {
        panic!("expected an event, got {:?}", guarded.reply());
    };
    let ordinal = *ordinal;
    rig.gate.advance_allowance_generation(&a, 2);
    assert_eq!(
        send(guarded).await,
        Sent::Refusal(FollowFrame::End {
            ordinal,
            end: FollowEnd::Refused,
        })
    );
}

/// The hand-over runs while the gate's read lock is held: an advance attempted from inside it
/// would have to wait, so no revocation falls between the check and the hand-over.
#[tokio::test]
async fn the_hand_over_runs_while_every_advance_must_wait() {
    let rig = Rig::open().await;
    let a = workspace(1);
    let reader = ticket_reader(person(2), &[&a]);
    let in_a = rig.add_session("in-a", Some(&a), true).await;
    rig.save(&in_a, finished("a1", 1, "dunlin")).await;
    let guarded = rig
        .connect()
        .page_guarded(&reader, page_request(&in_a))
        .await;
    let (_, guard) = guarded.into_parts();
    let ReleaseGuard::Fenced { barrier, .. } = guard else {
        panic!("an answered page is fenced");
    };
    assert!(!rig.gate.advance_would_wait(), "nothing holds the gate yet");
    let mut advance_waited = None;
    let observed = &mut advance_waited;
    let gate = std::sync::Arc::clone(&rig.gate);
    barrier
        .hand_over(Box::new(move || {
            *observed = Some(gate.advance_would_wait())
        }))
        .await
        .expect("the authority holds");
    assert_eq!(advance_waited, Some(true));
}

/// A refusal and a call ended before any caller was authorized say nothing about a session:
/// they are handed over as they are, and the refusal is the same bytes either way.
#[tokio::test]
async fn refusals_before_authorization_are_unfenced() {
    let rig = Rig::open().await;
    let (a, b) = (workspace(1), workspace(2));
    let in_a = rig.add_session("in-a", Some(&a), true).await;
    rig.save(&in_a, finished("a1", 1, "dunlin")).await;
    let outsider = ticket_reader(person(3), &[&b]);
    let connection = rig.connect();
    let inspect = connection
        .inspect_guarded(
            &outsider,
            InspectRequest {
                side_lease_id: None,
                address: in_a.address.clone(),
                read_version: ReadContractVersion::SERVED,
            },
        )
        .await;
    let (reply, guard) = inspect.into_parts();
    assert!(matches!(guard, ReleaseGuard::Unfenced));
    assert_eq!(reply, refused());
}

#[tokio::test]
async fn reattachment_after_preparation_refuses_queued_page_and_follow_frame() {
    let rig = Rig::open().await;
    let a = workspace(1);
    let reader = ticket_reader(person(2), &[&a]);
    let session = rig.add_session("drift", Some(&a), true).await;
    rig.save(&session, finished("a1", 1, "before")).await;
    let connection = rig.connect();
    let mut follow = live_follow(&connection, &reader, &session).await;
    rig.save(&session, finished("a2", 2, "queued")).await;
    let frame = follow.next_guarded_frame().await.unwrap();
    let page = connection
        .page_guarded(&reader, page_request(&session))
        .await;
    assert!(matches!(page.reply(), SessionCallResponse::Ok { .. }));
    rig.directory.move_attachment(&session.address.session_id);
    assert_eq!(send(page).await, Sent::Refusal(refused()));
    assert!(matches!(
        send(frame).await,
        Sent::Refusal(FollowFrame::End {
            end: FollowEnd::Refused,
            ..
        })
    ));
}
