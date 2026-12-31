//! R75, R76, R77, R73: rename writes the Router's title event before it answers, and its copy to
//! Central's list is retried until it matches, a failed publish never failing the rename; a title
//! Central's list could never take is refused and changes nothing; fork
//! needs read and drive, is refused where the agent cannot fork, registers the new session in
//! the same workspace, and an unknown fork is never retried; rewind is refused.

use switchboard_session_calls::{CommandAction, CommandEnding, CommandNextMove, CommandResponse};
use switchboard_session_command_service::ForkOutcome;
use switchboard_session_payloads::CommandRefusalCode;

use crate::support::command_rig::{Rig, drive_only, driver, person, reader, workspace};

fn rename(title: &str) -> CommandAction {
    CommandAction::RenameSession {
        title: title.to_owned(),
    }
}

fn fork() -> CommandAction {
    CommandAction::ForkSession { cut_item_id: None }
}

#[tokio::test]
async fn saved_state_refuses_new_work_but_preserves_replay_and_fork_capability() {
    use crate::support::command_rig::{auto, interrupt, queue, start, steer, turn, version};
    let rig = Rig::open().await;
    let sender = driver(person(1), &workspace(1));
    let session = rig.add_session("saved-state", Some(&workspace(1))).await;
    rig.agent.set_capabilities(true, false);
    let original = rig.command(&session, &rig.new_request_id(), rename("before"));
    let saved = rig.ending(&sender, original.clone()).await;
    assert!(matches!(saved, CommandEnding::Renamed { .. }));
    let mut rows = rig.event_rows().await;

    for reason in [
        CommandRefusalCode::SessionClosed,
        CommandRefusalCode::SessionArchived,
    ] {
        rig.agent.refuse_new_work(reason);
        assert_eq!(rig.ending(&sender, original.clone()).await, saved);
        for action in [
            auto("/compact"),
            start("go", rig.idle_state(&session).await),
            steer("change", &turn("active")),
            interrupt(&turn("active")),
            queue("later"),
            CommandAction::ResumeQueue,
            CommandAction::DeleteQueued {
                target_request_id: rig.new_request_id(),
                expected_version: version(1),
            },
            CommandAction::PullBackQueued {
                target_request_id: rig.new_request_id(),
                expected_version: version(1),
            },
            CommandAction::SendQueuedNow {
                target_request_id: rig.new_request_id(),
                expected_version: version(1),
            },
            rename("after"),
        ] {
            let result = rig
                .ending(
                    &sender,
                    rig.command(&session, &rig.new_request_id(), action),
                )
                .await;
            assert!(
                matches!(result, CommandEnding::Refused { reason: actual, event_number: None, .. } if actual == reason),
                "{result:?}"
            );
        }
        assert_eq!(rig.event_rows().await, rows);
        let forked = rig
            .ending(
                &sender,
                rig.command(&session, &rig.new_request_id(), fork()),
            )
            .await;
        assert!(matches!(
            forked,
            CommandEnding::Refused {
                reason: CommandRefusalCode::ForkUnsupported,
                ..
            }
        ));
        rows += 1;
        assert_eq!(rig.event_rows().await, rows);
        assert_eq!(rig.agent.call_count(), 0);
        assert_eq!(
            rig.central.title_of(&session.key).as_deref(),
            Some("before")
        );
    }
}

#[tokio::test]
async fn a_turn_ending_while_closed_does_not_claim_the_waiting_prompt() {
    use crate::support::command_rig::{queue, turn};
    let rig = Rig::open().await;
    let sender = driver(person(1), &workspace(1));
    let session = rig.add_session("closed-queue", Some(&workspace(1))).await;
    let queued_id = rig.new_request_id();
    rig.agent.begin_turn(turn("active"));
    let queued = rig
        .ending(&sender, rig.command(&session, &queued_id, queue("later")))
        .await;
    assert!(matches!(queued, CommandEnding::Queued { .. }));
    let before = rig.waiting(&session).await;

    rig.agent.refuse_new_work(CommandRefusalCode::SessionClosed);
    rig.end_turn(&session).await;
    rig.service.dispatch_waiting(&session.key).await;

    assert_eq!(rig.agent.prompt_calls_for(&queued_id), 0);
    let mut expected = before;
    for entry in &mut expected {
        entry.state = switchboard_session_log::WaitingState::Paused;
        entry.hold_reason = Some(switchboard_session_payloads::WaitingReason::SessionClosed);
        entry.version += 1;
    }
    assert_eq!(rig.waiting(&session).await, expected);
}

#[tokio::test]
async fn an_empty_title_is_refused_and_a_rename_is_saved_before_it_is_answered() {
    let rig = Rig::open().await;
    let sender = driver(person(1), &workspace(1));
    let session = rig.add_session("rename", Some(&workspace(1))).await;

    let empty = rig
        .ending(
            &sender,
            rig.command(&session, &rig.new_request_id(), rename("   ")),
        )
        .await;
    let renamed = rig
        .ending(
            &sender,
            rig.command(&session, &rig.new_request_id(), rename("Release notes")),
        )
        .await;
    let saved = rig
        .writer
        .latest_title(&session.key)
        .await
        .expect("title")
        .expect("a title event");

    assert!(
        matches!(
            empty,
            CommandEnding::Refused {
                reason: CommandRefusalCode::EmptyTitle,
                ..
            }
        ),
        "{empty:?}"
    );
    let CommandEnding::Renamed {
        event_number,
        title,
    } = renamed
    else {
        panic!("expected a rename, got {renamed:?}");
    };
    assert_eq!(title, "Release notes");
    assert_eq!(saved.title, "Release notes");
    assert!(
        saved.title_event_number <= event_number,
        "saved before the answer named it"
    );
    assert_eq!(
        rig.central.title_of(&session.key).as_deref(),
        Some("Release notes")
    );
    assert_eq!(rig.agent.call_count(), 0, "a rename calls no agent");
}

#[tokio::test]
async fn a_refused_publish_never_fails_the_rename_and_is_retried_until_central_matches() {
    let rig = Rig::open().await;
    let sender = driver(person(1), &workspace(1));
    let session = rig.add_session("publish", Some(&workspace(1))).await;
    rig.central.refuse_next_publishes(2);

    let renamed = rig
        .ending(
            &sender,
            rig.command(&session, &rig.new_request_id(), rename("Kept title")),
        )
        .await;
    let after_answer = rig.central.title_of(&session.key);
    rig.service.publish_pending_titles().await;
    let after_first_retry = rig.central.title_of(&session.key);
    rig.service.publish_pending_titles().await;

    assert!(
        matches!(renamed, CommandEnding::Renamed { .. }),
        "{renamed:?}"
    );
    assert_eq!(after_answer, None);
    assert_eq!(after_first_retry, None);
    assert_eq!(
        rig.central.title_of(&session.key).as_deref(),
        Some("Kept title")
    );
    assert_eq!(rig.central.publish_attempts(), 3);
    assert!(
        rig.writer
            .unpublished_titles()
            .await
            .expect("titles")
            .titles
            .is_empty()
    );
    rig.service.publish_pending_titles().await;
    assert_eq!(
        rig.central.publish_attempts(),
        3,
        "a matched title is not published again"
    );
}

/// Wrong behavior rejected: a title Central's list could never take is answered `Renamed` and
/// stored, or replaces the earlier title; or the longest title Central takes is refused, or lost
/// when Central is away; or a refusal stops the next valid rename.
#[tokio::test]
async fn a_title_central_could_never_take_is_refused_and_the_earlier_title_stays() {
    // Arrange: the longest title, renamed while Central is away and then published. The limit
    // is on the trimmed title.
    let rig = Rig::open().await;
    let sender = driver(person(1), &workspace(1));
    let session = rig.add_session("title-limit", Some(&workspace(1))).await;
    let longest = "é".repeat(512);
    rig.central.refuse_next_publishes(1);
    let accepted = rig
        .ending(
            &sender,
            rig.command(
                &session,
                &rig.new_request_id(),
                rename(&format!("  {longest}  ")),
            ),
        )
        .await;
    let while_away = rig.central.title_of(&session.key);
    rig.service.publish_pending_titles().await;
    let once_back = rig.central.title_of(&session.key);
    let stored = rig.writer.latest_title(&session.key).await.expect("title");
    let attempts = rig.central.publish_attempts();

    // Act: titles past the limit, one of them by a single character, and one with NUL.
    let mut refusals = Vec::new();
    for title in [format!("{longest}a"), "a".repeat(1_025), "a\0b".to_owned()] {
        refusals.push(
            rig.ending(
                &sender,
                rig.command(&session, &rig.new_request_id(), rename(&title)),
            )
            .await,
        );
    }
    rig.service.publish_pending_titles().await;
    let stored_after_refusals = rig.writer.latest_title(&session.key).await.expect("title");
    let central_after_refusals = rig.central.title_of(&session.key);
    let attempts_after_refusals = rig.central.publish_attempts();
    let renamed_again = rig
        .ending(
            &sender,
            rig.command(&session, &rig.new_request_id(), rename("Shorter title")),
        )
        .await;

    // Assert
    assert!(
        matches!(&accepted, CommandEnding::Renamed { title, .. } if *title == longest),
        "{accepted:?}"
    );
    assert_eq!(while_away, None);
    assert_eq!(once_back.as_ref(), Some(&longest));
    assert_eq!(refusals.len(), 3);
    for refused in &refusals {
        assert!(
            matches!(
                refused,
                CommandEnding::Refused {
                    reason: CommandRefusalCode::ContentUnsupported,
                    next: CommandNextMove::Nothing,
                    event_number: Some(_),
                    ..
                }
            ),
            "{refused:?}"
        );
    }
    assert_eq!(stored_after_refusals, stored, "no title event was written");
    assert_eq!(central_after_refusals, Some(longest));
    assert_eq!(attempts_after_refusals, attempts, "nothing was offered");
    assert!(
        matches!(renamed_again, CommandEnding::Renamed { .. }),
        "{renamed_again:?}"
    );
    assert_eq!(
        rig.central.title_of(&session.key).as_deref(),
        Some("Shorter title")
    );
}

#[tokio::test]
async fn a_fork_needs_read_and_drive_and_is_refused_where_the_agent_cannot_fork() {
    let rig = Rig::open().await;
    let shared = workspace(1);
    let session = rig.add_session("fork-guard", Some(&shared)).await;
    rig.agent.set_capabilities(true, false);
    let rows = rig.event_rows().await;

    let drive_without_read = rig
        .submit(
            &drive_only(person(3), &shared),
            rig.command(&session, &rig.new_request_id(), fork()),
        )
        .await;
    let read_without_drive = rig
        .submit(
            &reader(person(4), &shared),
            rig.command(&session, &rig.new_request_id(), fork()),
        )
        .await;
    assert_eq!(
        rig.event_rows().await,
        rows,
        "the generic refusals write nothing"
    );
    let unsupported = rig
        .ending(
            &driver(person(1), &shared),
            rig.command(&session, &rig.new_request_id(), fork()),
        )
        .await;
    let rewind = rig
        .ending(
            &driver(person(1), &shared),
            rig.command(
                &session,
                &rig.new_request_id(),
                CommandAction::RewindSession,
            ),
        )
        .await;

    assert_eq!(drive_without_read, CommandResponse::Refused);
    assert_eq!(read_without_drive, CommandResponse::Refused);
    assert!(
        matches!(
            unsupported,
            CommandEnding::Refused {
                reason: CommandRefusalCode::ForkUnsupported,
                ..
            }
        ),
        "{unsupported:?}"
    );
    assert!(
        matches!(
            rewind,
            CommandEnding::Refused {
                reason: CommandRefusalCode::RewindUnsupported,
                ..
            }
        ),
        "{rewind:?}"
    );
    assert_eq!(rig.agent.forks(), 0, "the agent was never asked to fork");
}

#[tokio::test]
async fn a_fork_registers_the_new_session_in_the_same_workspace_and_a_repeat_forks_nothing() {
    let rig = Rig::open().await;
    let shared = workspace(1);
    let sender = driver(person(1), &shared);
    let session = rig.add_session("fork", Some(&shared)).await;
    rig.agent.script_fork(ForkOutcome::Forked {
        child_session_id: "forked-child".parse().expect("child"),
    });
    let request = rig.command(&session, &rig.new_request_id(), fork());

    let forked = rig.ending(&sender, request.clone()).await;
    let repeated = rig.ending(&sender, request).await;

    let CommandEnding::Forked { child, .. } = &forked else {
        panic!("expected a fork, got {forked:?}");
    };
    assert_eq!(child.session_id.as_str(), "forked-child");
    assert_eq!(repeated, forked, "the saved answer");
    assert_eq!(rig.agent.forks(), 1);
    let registered = rig.central.registrations();
    assert_eq!(registered.len(), 1);
    assert_eq!(
        registered
            .first()
            .and_then(|child| child.workspace_id.clone()),
        Some(shared)
    );
}

#[tokio::test]
async fn a_fork_whose_answer_is_lost_is_unknown_and_never_retried() {
    let rig = Rig::open().await;
    let shared = workspace(1);
    let sender = driver(person(1), &shared);
    let session = rig.add_session("fork-lost", Some(&shared)).await;
    rig.agent.script_fork(ForkOutcome::Lost);
    let request = rig.command(&session, &rig.new_request_id(), fork());

    let lost = rig.ending(&sender, request.clone()).await;
    let repeated = rig.ending(&sender, request).await;

    assert!(
        matches!(lost, CommandEnding::MayHaveHappened { .. }),
        "{lost:?}"
    );
    assert_eq!(repeated, lost);
    assert_eq!(rig.agent.forks(), 1, "never retried on its own");
    assert!(
        rig.central.registrations().is_empty(),
        "nothing registered or shown"
    );
}

#[tokio::test]
async fn caller_deadline_does_not_cancel_the_child_binding() {
    use crate::support::made_up_agent::CallHold;
    use std::sync::Arc;

    let rig = Rig::open().await;
    let sender = driver(person(1), &workspace(1));
    let session = rig.add_session("deadline", Some(&workspace(1))).await;
    rig.agent.script_fork(ForkOutcome::Forked {
        child_session_id: "late-binding".parse().expect("child"),
    });
    let hold = Arc::new(CallHold::default());
    *rig.central.fork_binding_hold.lock().expect("binding") = Some(hold.clone());
    let request = rig.command(&session, &rig.new_request_id(), fork());
    let (answer, ()) = tokio::join!(rig.ending(&sender, request.clone()), async {
        hold.arrived().await;
        rig.clock
            .advance(std::time::Duration::from_secs(60))
            .expect("advance");
    });
    assert!(matches!(answer, CommandEnding::MayHaveHappened { .. }));
    assert_eq!(rig.ending(&sender, request.clone()).await, answer);
    hold.release();
    for _ in 0..1000 {
        if matches!(
            rig.ending(&sender, request.clone()).await,
            CommandEnding::Forked { .. }
        ) {
            assert_eq!(rig.agent.forks(), 1);
            return;
        }
    }
    panic!("binding never completed");
}

#[tokio::test]
async fn cold_compaction_claims_before_restore_and_refuses_inexact_history() {
    use switchboard_session_command_service::RestoreOutcome;
    {
        let action = CommandAction::CompactSession;
        let rig = Rig::open().await;
        let shared = workspace(1);
        let session = rig.add_session("cold", Some(&shared)).await;
        let sender = driver(person(1), &shared);
        rig.agent.set_loaded(false);
        rig.agent
            .set_restore(RestoreOutcome::NotExact { detail: None });
        let request = rig.command(&session, &rig.new_request_id(), action);
        let result = rig.ending(&sender, request.clone()).await;
        assert!(
            matches!(
                result,
                CommandEnding::Refused {
                    reason: CommandRefusalCode::HistoryNotRestored,
                    ..
                }
            ),
            "{result:?}"
        );
        let rows = rig
            .writer
            .request_events(&session.key, request.request_id.as_str())
            .await
            .expect("events");
        assert_eq!(rows.len(), 3);
        assert!(matches!(
            rows[1].record.payload,
            switchboard_session_log::SessionLogEventPayload::Command {
                command: switchboard_session_log::CommandEvent::Claimed { .. }
            }
        ));
        assert_eq!(rig.agent.forks(), 0);
        assert_eq!(rig.ending(&sender, request).await, result);
    }
}

#[tokio::test]
async fn archive_replay_survives_a_failed_completed_archive_lookup() {
    use sqlx::Connection;
    let rig = Rig::open().await;
    let shared = workspace(1);
    let session = rig.add_session("archive-index", Some(&shared)).await;
    let sender = driver(person(1), &shared);
    let request = rig.command(
        &session,
        &rig.new_request_id(),
        CommandAction::ArchiveSession,
    );
    let saved = rig.ending(&sender, request.clone()).await;
    assert!(matches!(saved, CommandEnding::Archived { .. }));
    rig.directory.settle(&session.address.session_id);
    let before = rig.newest(&session).await;
    let mut connection =
        sqlx::SqliteConnection::connect(&format!("sqlite://{}", rig.path.display()))
            .await
            .expect("open");
    sqlx::query("DROP INDEX completed_archive")
        .execute(&mut connection)
        .await
        .expect("remove only the fixture's completed-archive index");
    connection.close().await.expect("close");
    let head = rig
        .writer
        .head(&session.key)
        .await
        .expect("head")
        .expect("parent");
    assert!(
        rig.writer
            .completed_archive(&head.session_log_id)
            .await
            .is_err()
    );
    assert_eq!(rig.ending(&sender, request).await, saved);
    let fresh = rig.command(
        &session,
        &rig.new_request_id(),
        CommandAction::ArchiveSession,
    );
    assert!(matches!(
        rig.ending(&sender, fresh).await,
        CommandEnding::Refused {
            reason: CommandRefusalCode::RecordingBehind,
            ..
        }
    ));
    assert_eq!(rig.newest(&session).await, before);
}

#[tokio::test]
async fn a_parent_takes_a_prompt_stop_and_close_while_its_fork_waits_for_the_agent() {
    use crate::support::{
        command_rig::{auto, interrupt},
        made_up_agent::CallHold,
    };
    let rig = Rig::open().await;
    let shared = workspace(1);
    let sender = driver(person(1), &shared);
    let session = rig.add_session("parent", Some(&shared)).await;
    let hold = std::sync::Arc::new(CallHold::default());
    *rig.agent.fork_hold.lock().expect("fork hold") = Some(hold.clone());
    rig.agent.script_fork(ForkOutcome::Forked {
        child_session_id: "child".parse().expect("child"),
    });
    let command = |action| rig.command(&session, &rig.new_request_id(), action);
    let (answer, ()) = tokio::join!(rig.ending(&sender, command(fork())), async {
        hold.arrived().await;
        let CommandEnding::Started { turn_id, .. } =
            rig.ending(&sender, command(auto("parent prompt"))).await
        else {
            panic!("parent prompt did not start");
        };
        assert!(matches!(
            rig.ending(&sender, command(interrupt(&turn_id))).await,
            CommandEnding::StopRequested { .. }
        ));
        assert_eq!(rig.agent.interrupts(), 1);
        assert!(matches!(
            rig.ending(&sender, command(CommandAction::CloseSession))
                .await,
            CommandEnding::Closed { .. }
        ));
        hold.release();
    });
    assert!(matches!(answer, CommandEnding::Forked { .. }));
}

#[tokio::test]
async fn shutdown_cancels_a_held_agent_and_restart_never_asks_for_the_fork_again() {
    use crate::support::made_up_agent::CallHold;
    let rig = Rig::open().await;
    let shared = workspace(1);
    let sender = driver(person(1), &shared);
    let session = rig.add_session("stopping", Some(&shared)).await;
    let hold = std::sync::Arc::new(CallHold::default());
    *rig.agent.fork_hold.lock().expect("fork hold") = Some(hold.clone());
    let request = rig.command(&session, &rig.new_request_id(), fork());
    let (answer, ()) = tokio::join!(rig.ending(&sender, request.clone()), async {
        hold.arrived().await;
        rig.service.stop_forks().await;
    });
    assert!(matches!(
        answer,
        CommandEnding::MayHaveHappened { event_number: 2 }
    ));
    let rig = rig.restart().await;
    assert_eq!(rig.ending(&sender, request).await, answer);
    assert_eq!(rig.agent.forks(), 1);
    assert!(rig.central.registrations().is_empty());
}
