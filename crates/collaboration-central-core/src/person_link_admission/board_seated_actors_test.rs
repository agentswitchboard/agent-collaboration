use super::session_liveness;
use central_link_protocol::person_link_rpc::PersonSessionLiveness;
use fleet_identity_protocol::SessionRecipientStanding;

/// E4: only a session Central would hand a message to now is `active`; an
/// ended, detached or disallowed session is `offline`, and a session actor
/// whose session is gone cannot be shown as a session.
#[test]
fn seated_session_liveness_follows_recipient_standing() {
    let session = "019f0000-0000-7000-8000-00000000e001".parse().unwrap();
    assert_eq!(
        session_liveness(&SessionRecipientStanding::Live {
            session_id: session
        })
        .unwrap(),
        PersonSessionLiveness::Active
    );
    let session = "019f0000-0000-7000-8000-00000000e002".parse().unwrap();
    for standing in [
        SessionRecipientStanding::Detached {
            session_id: session,
        },
        SessionRecipientStanding::WorkspaceNotAllowed,
        SessionRecipientStanding::Ended,
    ] {
        assert_eq!(
            session_liveness(&standing).unwrap(),
            PersonSessionLiveness::Offline,
            "{standing:?}"
        );
    }
    assert!(session_liveness(&SessionRecipientStanding::Missing).is_err());
}

#[tokio::test]
async fn a_mixed_page_uses_one_standing_snapshot_and_keeps_the_requested_order() {
    use central_link_protocol::person_link_rpc::PersonBoardIdentity;
    use fleet_identity_protocol::SessionStandingRecord;
    use fleet_workspace_access::DisplayActorRecord;
    use std::collections::BTreeMap;
    use workspace_ids::{ActorIdentityId, SessionRef};
    let id = |n: u32| {
        format!("019f0000-0000-7000-8000-{n:012x}")
            .parse::<ActorIdentityId>()
            .unwrap()
    };
    let address = |n: u32| SessionRef {
        machine_id: id(n).as_str().parse().unwrap(),
        session_id: format!("session-{n}").parse().unwrap(),
    };
    let records = BTreeMap::from([
        (
            id(1),
            DisplayActorRecord::AgentSession {
                session: address(1),
                title: None,
            },
        ),
        (
            id(2),
            DisplayActorRecord::AgentSession {
                session: address(2),
                title: Some("Title".to_string()),
            },
        ),
        (
            id(3),
            DisplayActorRecord::Unknown(fleet_contracts::UnknownActorReason::NoIdentity),
        ),
    ]);
    let mut calls = 0;
    let mut failures = crate::display_actors::DisplayFailures::default();
    let actors = crate::display_actors::resolve_display_actors(
        vec![id(3), id(2), id(1)],
        Ok(records),
        async |ids| {
            calls += 1;
            assert_eq!(ids, [id(1), id(2)]);
            Ok(BTreeMap::from([
                (
                    id(1),
                    Ok(SessionStandingRecord {
                        address: address(4),
                        standing: SessionRecipientStanding::Live {
                            session_id: id(1).as_str().parse().unwrap(),
                        },
                    }),
                ),
                (
                    id(2),
                    Ok(SessionStandingRecord {
                        address: address(5),
                        standing: SessionRecipientStanding::Ended,
                    }),
                ),
            ]))
        },
        &mut failures,
    )
    .await
    .unwrap()
    .into_iter()
    .map(|(id, actor)| super::seated_actor(id, actor).unwrap())
    .collect::<Vec<_>>();
    assert_eq!(calls, 1);
    let [unknown, titled, moved] = actors.as_slice() else {
        panic!("missing actors")
    };
    assert_eq!(unknown.actor_id, id(3));
    assert_eq!(unknown.identity, PersonBoardIdentity::Unknown {});
    assert_eq!(unknown.display_name, "Unknown actor");
    assert_eq!(unknown.session_liveness, PersonSessionLiveness::Offline);
    assert_eq!((&unknown.machine_id, &unknown.session_id), (&None, &None));
    assert_eq!(titled.display_name, "Title");
    assert_eq!(titled.session_liveness, PersonSessionLiveness::Offline);
    assert_eq!(moved.display_name, "session-4");
    assert_eq!(
        moved.identity,
        PersonBoardIdentity::AgentSession {
            session: address(4)
        }
    );
    assert_eq!(moved.session_liveness, PersonSessionLiveness::Active);
    assert_eq!(moved.machine_id.as_ref(), Some(&address(4).machine_id));
    assert_eq!(moved.session_id.as_ref(), Some(&address(4).session_id));
}

#[tokio::test]
async fn failed_display_lookups_never_expose_unchecked_seats() {
    use crate::display_actors::{DisplayFailures, resolve_display_actors};
    use central_link_protocol::person_link_rpc::PersonBoardIdentity;
    use central_storage::StoreFailure;
    use fleet_workspace_access::DisplayActorRecord;
    use std::collections::BTreeMap;
    use workspace_ids::{ActorIdentityId, SessionRef};
    let person: ActorIdentityId = "019f0000-0000-7000-8000-00000000e010".parse().unwrap();
    let session: ActorIdentityId = "019f0000-0000-7000-8000-00000000e020".parse().unwrap();
    let person_id: workspace_ids::PersonId = person.as_str().parse().unwrap();
    let records = BTreeMap::from([
        (
            person.clone(),
            DisplayActorRecord::Person {
                person_id: person_id.clone(),
            },
        ),
        (
            session.clone(),
            DisplayActorRecord::AgentSession {
                session: SessionRef {
                    machine_id: session.as_str().parse().unwrap(),
                    session_id: "private".parse().unwrap(),
                },
                title: Some("private title".to_owned()),
            },
        ),
    ]);
    for identities in [Err(StoreFailure::Unavailable), Ok(records)] {
        let person_known = identities.is_ok();
        let mut failures = DisplayFailures::default();
        let actors = resolve_display_actors(
            vec![session.clone(), person.clone()],
            identities,
            async |_| {
                assert!(person_known);
                Err(StoreFailure::AnswerLost)
            },
            &mut failures,
        )
        .await
        .unwrap();
        let seats = actors
            .into_iter()
            .map(|(id, actor)| super::seated_actor(id, actor).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(seats.len(), 2);
        assert_eq!(seats[0].actor_id, session);
        assert_eq!(seats[1].actor_id, person);
        for seat in &seats {
            if person_known && seat.actor_id == person {
                assert_eq!(
                    seat.identity,
                    PersonBoardIdentity::Person {
                        person_id: person_id.clone()
                    }
                );
            } else {
                assert_eq!(seat.identity, PersonBoardIdentity::Unknown {});
                assert_eq!(seat.display_name, "Unknown actor");
                assert_eq!(seat.session_liveness, PersonSessionLiveness::Offline);
                assert_eq!((&seat.machine_id, &seat.session_id), (&None, &None));
            }
        }
    }
}
