use super::*;
use central_storage::{AlarmPublicationFailure, CorruptReason};
use workspace_ids::SessionRef;

fn actor(n: u32) -> ActorIdentityId {
    format!("019f0000-0000-7000-8000-{n:012x}").parse().unwrap()
}

fn address(n: u32) -> SessionRef {
    SessionRef {
        machine_id: actor(n).as_str().parse().unwrap(),
        session_id: format!("session-{n}").parse().unwrap(),
    }
}

fn session(n: u32) -> DisplayActorRecord {
    DisplayActorRecord::AgentSession {
        session: address(n),
        title: None,
    }
}

fn person() -> DisplayActorRecord {
    DisplayActorRecord::Person {
        person_id: actor(22).as_str().parse().unwrap(),
    }
}

fn reports(failures: DisplayFailures) -> Vec<(ActorDisplayFailure, usize)> {
    let mut events = Vec::new();
    let org: OrganizationId = actor(44).to_string().try_into().unwrap();
    let ws: WorkspaceId = actor(55).as_str().parse().unwrap();
    failures.report(&org, Some(&ws), ActorDisplaySurface::AgentReply, |event| {
        let CentralObservation::UnresolvedDisplayActors {
            organization,
            workspace,
            surface,
            reason,
            count,
        } = event
        else {
            panic!("unexpected observation")
        };
        assert_eq!(organization, org);
        assert_eq!(workspace.as_ref(), Some(&ws));
        assert_eq!(surface, ActorDisplaySurface::AgentReply);
        assert!(!reason.to_string().contains(actor(1).as_str()));
        events.push((reason, count));
    });
    events
}

#[tokio::test]
async fn failed_lookup_preserves_only_checked_names_and_counts_the_failed_stage() {
    for error in [
        StoreFailure::Unavailable,
        StoreFailure::AnswerLost,
        StoreFailure::Corrupt {
            reason: CorruptReason::BadValue {
                column: actor(1).to_string(),
            },
        },
    ] {
        let mut failures = DisplayFailures::default();
        let ids = vec![actor(1), actor(2), actor(3)];
        let resolved = resolve_display_actors(
            ids.clone(),
            Err(error.clone()),
            async |_| panic!("no identity to check"),
            &mut failures,
        )
        .await
        .unwrap();
        assert_eq!(resolved.len(), 3);
        assert!(agent_views(resolved).is_empty());
        assert_eq!(
            reports(failures),
            [(ActorDisplayFailure::LookupFailed(error.clone()), 3)]
        );

        let mut failures = DisplayFailures::default();
        let records = Records::from([
            (actor(1), session(1)),
            (actor(2), person()),
            (actor(3), session(3)),
        ]);
        let resolved = resolve_display_actors(
            ids,
            Ok(records),
            async |sessions| {
                assert_eq!(sessions, [actor(1), actor(3)]);
                Err(error.clone())
            },
            &mut failures,
        )
        .await
        .unwrap();
        let views = agent_views(resolved);
        assert_eq!(views.len(), 1);
        assert_eq!(views[0].actor_identity_id, actor(2));
        assert_eq!(
            views[0].identity,
            Identity::Person {
                person_id: actor(22).as_str().parse().unwrap()
            }
        );
        assert_eq!(views[0].session_liveness, None);
        assert_eq!(
            reports(failures),
            [(ActorDisplayFailure::LookupFailed(error), 2)]
        );
    }
}

#[tokio::test]
async fn both_display_reads_propagate_every_alarm_failure() {
    for reason in [
        AlarmPublicationFailure::ClockUnavailable,
        AlarmPublicationFailure::EarliestDueOutOfRange,
        AlarmPublicationFailure::NowOutOfRange,
        AlarmPublicationFailure::NoLaterGridMark,
    ] {
        let error = StoreFailure::AlarmUnpublishable { reason };
        for identities in [
            Err(error.clone()),
            Ok(Records::from([(actor(1), session(1))])),
        ] {
            let mut failures = DisplayFailures::default();
            let result = resolve_display_actors(
                vec![actor(1)],
                identities,
                async |_| Err(error.clone()),
                &mut failures,
            )
            .await;
            assert_eq!(result.err(), Some(error.clone()));
            assert!(reports(failures).is_empty());
        }
    }
}

#[tokio::test]
async fn absent_and_missing_standings_join_missing_bindings_in_one_warning() {
    use UnknownActorReason::{BindingGone, Contradictory, NoDisplayForm, NoIdentity};
    let records = Records::from([
        (actor(1), session(1)),
        (actor(2), person()),
        (actor(3), session(3)),
        (actor(4), session(4)),
        (actor(5), DisplayActorRecord::Unknown(BindingGone)),
        (actor(6), DisplayActorRecord::Unknown(NoIdentity)),
        (actor(7), DisplayActorRecord::Unknown(NoDisplayForm)),
        (actor(8), DisplayActorRecord::Unknown(Contradictory)),
        (actor(9), DisplayActorRecord::Unknown(Contradictory)),
    ]);
    let mut failures = DisplayFailures::default();
    let resolved = resolve_display_actors(
        (1..=9).map(actor).collect(),
        Ok(records),
        async |sessions| {
            assert_eq!(sessions, [actor(1), actor(3), actor(4)]);
            Ok(Standings::from([
                (
                    actor(1),
                    Ok(SessionStandingRecord {
                        address: address(11),
                        standing: SessionRecipientStanding::Missing,
                    }),
                ),
                (
                    actor(4),
                    Ok(SessionStandingRecord {
                        address: address(14),
                        standing: SessionRecipientStanding::Ended,
                    }),
                ),
            ]))
        },
        &mut failures,
    )
    .await
    .unwrap();
    let views = agent_views(resolved);
    assert_eq!(views.len(), 2);
    assert_eq!(views[0].actor_identity_id, actor(4));
    assert_eq!(
        views[0].identity,
        Identity::AgentSession {
            session: address(14)
        }
    );
    assert_eq!(views[0].session_liveness, Some(SessionActorLiveness::Ended));
    assert_eq!(views[1].actor_identity_id, actor(2));
    assert_eq!(
        reports(failures),
        [
            (NoIdentity, 1),
            (BindingGone, 3),
            (NoDisplayForm, 1),
            (Contradictory, 2)
        ]
        .map(|(reason, count)| (ActorDisplayFailure::Unknown(reason), count))
    );
}

#[test]
fn corrupt_column_text_never_enters_the_warning() {
    hegel::Hegel::new(|case: hegel::TestCase| {
        let column: String = case.draw(hegel::generators::text());
        for reason in [
            CorruptReason::MissingColumn {
                column: column.clone(),
            },
            CorruptReason::UnknownKind {
                column: column.clone(),
            },
            CorruptReason::BadValue { column },
        ] {
            let mut failures = DisplayFailures::default();
            let records = failures
                .identities(&[actor(1)], Err(StoreFailure::Corrupt { reason }))
                .unwrap();
            assert!(records.is_empty());
            let events = reports(failures);
            assert_eq!(events.len(), 1);
            assert_eq!(events[0].0.to_string(), "LookupFailed(Corrupt)");
            assert_eq!(events[0].1, 1);
        }
    })
    .settings(hegel::Settings::new().test_cases(2000))
    .run();
}
