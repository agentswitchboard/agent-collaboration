//! R70 at the three checks, with actual feed frames and a real saved queue.
use super::recording::Watches;
use super::recovery::{check_pastes, check_pastes_with_runnable, waiting_pastes};
use super::{stop, two_kib_body};
use crate::support::authority_feed::{snapshot, sync};
use crate::support::command_rig::{
    Rig, auto, driver_in, interrupt, person, turn, version, workspace,
};
use central_link_protocol::ticket_authority_feed::{
    AuthorityDelta, AuthorityFloor, RevocationPush, TicketAuthorityFeedFrame,
};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use switchboard_central_link::ticket_authority_lane::TicketAuthoritySink;
use switchboard_session_calls::{CommandAction, CommandEnding, CommandResponse};
use switchboard_session_command_service::{CommandStep, CommandStepProbe};
use switchboard_session_ports::{
    TicketAuthorityFloors, VerifiedReadPrincipal,
    test_support::{
        FIXTURE_TICKET_KID, bound_workspace_ticket_reader, drive_grant, fixture_feed_epoch,
        read_grant, ticket_binding,
    },
};
use switchboard_session_read_service::WaitingPermission;
use switchboard_ticket_authority::TicketAuthorityGate;
use workspace_ids::TicketAuthoritySyncId;

pub(super) fn reconnect_id() -> TicketAuthoritySyncId {
    "019f0000-0000-7000-8000-00000000fe05"
        .parse()
        .expect("sync")
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(super) enum Change {
    Offline,
    MissingOrganization,
    MissingPerson,
    MissingMember,
    MissingAllowance,
    MissingKey,
    Stopped,
    Inactive,
    Removed,
    Disallowed,
    Revoked,
    Policy,
    Person,
    Role,
    Generation,
    Retired,
    RevokedWhileAway,
    Reconnected,
}

pub(super) const CHANGES: [Change; 18] = [
    Change::Offline,
    Change::MissingOrganization,
    Change::MissingPerson,
    Change::MissingMember,
    Change::MissingAllowance,
    Change::MissingKey,
    Change::Stopped,
    Change::Inactive,
    Change::Removed,
    Change::Disallowed,
    Change::Revoked,
    Change::Policy,
    Change::Person,
    Change::Role,
    Change::Generation,
    Change::Retired,
    Change::RevokedWhileAway,
    Change::Reconnected,
];

impl Change {
    pub(super) fn apply(self, feed: &TicketAuthorityGate) {
        use Change as C;
        if self == C::RevokedWhileAway {
            C::Retired.apply(feed);
            feed.link_lost();
            // Central revokes the retired key while disconnected. The new
            // snapshot excludes it and the Mac never sees a revocation push.
            sync_after_removal(feed);
            return;
        }
        if self == C::Offline {
            feed.link_lost();
            return;
        }
        let mut chunk = snapshot(reconnect_id());
        chunk.floors.retain(|floor| {
            !matches!(
                (self, floor),
                (C::MissingOrganization, AuthorityFloor::Organization { .. })
                    | (C::MissingPerson, AuthorityFloor::Person { .. })
                    | (C::MissingMember, AuthorityFloor::Membership { .. })
                    | (C::MissingAllowance, AuthorityFloor::Allowance { .. })
            )
        });
        if self == C::MissingKey {
            chunk.ticket_keys.clear();
        }
        sync(feed, chunk);
        let kid = FIXTURE_TICKET_KID.parse().expect("fixture");
        let delta = match self {
            C::Revoked => AuthorityDelta::TicketKeyRevoked { kid },
            C::Retired => AuthorityDelta::TicketKeyRetired { kid },
            C::Stopped | C::Policy => AuthorityDelta::Floor {
                floor: AuthorityFloor::Organization {
                    revision: 2,
                    admits: self == C::Policy,
                },
            },
            C::Inactive | C::Person => AuthorityDelta::Floor {
                floor: AuthorityFloor::Person {
                    person_id: person(1),
                    revision: 2,
                    admits: self == C::Person,
                },
            },
            C::Removed | C::Role => AuthorityDelta::Floor {
                floor: AuthorityFloor::Membership {
                    person_id: person(1),
                    workspace_id: workspace(1),
                    workspace_auth_epoch: 2,
                    reads_sessions: self == C::Role,
                },
            },
            C::Disallowed | C::Generation => AuthorityDelta::Floor {
                floor: AuthorityFloor::Allowance {
                    workspace_id: workspace(1),
                    allowance_generation: 2,
                    active: self == C::Generation,
                },
            },
            _ => return,
        };
        assert!(feed.receive(TicketAuthorityFeedFrame::Push(RevocationPush {
            sync_id: reconnect_id(),
            stream_seq: 1,
            delta,
        })));
    }

    pub(super) fn waits_for_feed(self) -> bool {
        matches!(
            self,
            Self::Offline
                | Self::MissingOrganization
                | Self::MissingPerson
                | Self::MissingMember
                | Self::MissingAllowance
                | Self::MissingKey
                | Self::RevokedWhileAway
        )
    }

    pub(super) fn allows(self) -> bool {
        matches!(self, Self::Retired | Self::Reconnected)
    }

    fn assert_result(self, result: WaitingPermission) {
        use Change as C;
        match self {
            C::Reconnected | C::Retired => assert_eq!(result, WaitingPermission::Deliver),
            C::Stopped | C::Inactive | C::Removed | C::Disallowed | C::Revoked => {
                assert_eq!(result, WaitingPermission::Withdrawn)
            }
            C::Role | C::Person | C::Generation | C::Policy => {
                assert_eq!(result, WaitingPermission::Changed)
            }
            _ => assert!(
                matches!(result, WaitingPermission::Unknown { .. }),
                "{self:?}: {result:?}"
            ),
        }
    }
}

#[derive(Default)]
pub(super) struct FeedCut(Mutex<Option<(CommandStep, Change, Arc<TicketAuthorityGate>)>>);
impl FeedCut {
    pub(super) fn was_taken(&self) -> bool {
        self.0.lock().expect("checked").is_none()
    }
    pub(super) fn arm(&self, rig: &Rig, step: CommandStep, change: Change) {
        *self.0.lock().expect("arm") = Some((step, change, rig.feed.clone()));
    }
}
impl CommandStepProbe for FeedCut {
    fn reached(&self, step: CommandStep) {
        let mut cut = self.0.lock().expect("step");
        if cut.as_ref().is_some_and(|(at, _, _)| *at == step) {
            let (_, change, feed) = cut.take().expect("armed");
            change.apply(&feed);
        }
    }
}

#[tokio::test]
async fn each_feed_result_before_body_after_body_and_after_claim() {
    for change in CHANGES {
        for at in [
            None,
            Some(CommandStep::PromptBodyRead),
            Some(CommandStep::ClaimFlushed),
        ] {
            let cut = Arc::new(FeedCut::default());
            let rig = Rig::open_with_steps(cut.clone()).await;
            let (session, ids) = waiting_pastes(&rig, 1).await;
            let entry = rig.waiting(&session).await.remove(0);
            if let Some(step) = at {
                cut.arm(&rig, step, change);
            } else {
                change.apply(&rig.feed);
            }
            rig.end_turn(&session).await;
            assert!(cut.was_taken(), "{at:?}");
            change.assert_result(rig.gate.waiting_permission(&entry.authority));
            check_pastes_with_runnable(
                &rig,
                &session,
                &ids,
                if change.allows() { ids.first() } else { None },
                if change.waits_for_feed() { &ids } else { &[] },
            )
            .await;
            if !change.allows() {
                let parked = rig.waiting(&session).await.remove(0);
                assert_eq!(
                    parked.version,
                    1 + u32::from(at == Some(CommandStep::ClaimFlushed))
                        + u32::from(!change.waits_for_feed())
                );
            }
        }
    }
}

#[tokio::test]
async fn ready_listener_rechecks_once_after_outage_and_preserves_fifo_or_all_texts() {
    for after_claim in [false, true] {
        for change in [Change::Reconnected, Change::Role, Change::Removed] {
            let cut = Arc::new(FeedCut::default());
            let rig = Rig::open_with_steps(cut.clone()).await;
            let (session, ids) = waiting_pastes(&rig, 3).await;
            let watches = Watches::start(&rig);
            if after_claim {
                cut.arm(&rig, CommandStep::ClaimFlushed, Change::Offline);
            } else {
                rig.feed.link_lost();
            }
            rig.end_turn(&session).await;
            check_pastes_with_runnable(&rig, &session, &ids, None, &ids).await;
            let before = rig
                .waiting(&session)
                .await
                .last()
                .expect("last queued")
                .version;
            // Put any change in the snapshot itself, before the ready notification.
            let mut chunk = snapshot(reconnect_id());
            for floor in &mut chunk.floors {
                if let AuthorityFloor::Membership {
                    workspace_auth_epoch,
                    reads_sessions,
                    ..
                } = floor
                    && change != Change::Reconnected
                {
                    *workspace_auth_epoch = 2;
                    *reads_sessions = change == Change::Role;
                }
            }
            sync(&rig.feed, chunk.clone());
            if change == Change::Reconnected {
                while rig.agent.running().is_none() {
                    tokio::task::yield_now().await;
                }
                for (index, id) in ids.iter().enumerate() {
                    assert_eq!(
                        rig.agent.prompt_for(id).expect("next in order").text,
                        two_kib_body(u8::try_from(index).expect("index"))
                    );
                    rig.end_turn(&session).await;
                }
                assert!(rig.waiting(&session).await.is_empty());
                for id in ids {
                    assert_eq!(rig.agent.prompt_calls_for(&id), 1);
                }
            } else {
                while rig
                    .waiting(&session)
                    .await
                    .last()
                    .expect("last held")
                    .version
                    < before + 1
                {
                    tokio::task::yield_now().await;
                }
                let held = rig.waiting(&session).await;
                let expected = if change == Change::Removed {
                    switchboard_session_payloads::WaitingReason::SenderMayNotDrive
                } else {
                    switchboard_session_payloads::WaitingReason::ConfirmNeeded
                };
                assert!(held.iter().all(|entry| entry.hold_reason == Some(expected)));
                check_pastes(&rig, &session, &ids, None).await;
                chunk.sync_id = fixture_feed_epoch();
                sync(&rig.feed, chunk);
                rig.service.dispatch_waiting(&session.key).await;
                check_pastes(&rig, &session, &ids, None).await;
                assert_eq!(rig.waiting(&session).await, held);
            }
            watches.close().await;
        }
    }
}

#[tokio::test]
async fn stop_restart_and_agent_loss_cancel_reconnect_but_delete_does_not() {
    for action in ["stop", "restart", "gone", "delete"] {
        let mut rig = Rig::open().await;
        let (session, ids) = waiting_pastes(&rig, 2).await;
        // The other driver still has a complete grant while the queue
        // lacks the original sender's floor.
        let mut partial = snapshot(reconnect_id());
        partial.floors.retain(|floor| {
            !matches!(floor,
            AuthorityFloor::Person { person_id, .. } if *person_id == person(1))
        });
        sync(&rig.feed, partial);
        rig.end_turn(&session).await;
        check_pastes_with_runnable(&rig, &session, &ids, None, &ids).await;
        let sender = driver_in(reconnect_id(), person(2), &workspace(1));
        match action {
            "stop" => {
                let target = turn("external");
                rig.agent.begin_turn(target.clone());
                let command = rig.command(&session, &rig.new_request_id(), interrupt(&target));
                assert!(matches!(
                    rig.ending(&sender, command).await,
                    CommandEnding::StopRequested { .. }
                ));
                rig.end_turn(&session).await;
            }
            "restart" => rig = rig.restart().await,
            "gone" => {
                rig.agent.set_loaded(false);
                rig.service.dispatch_waiting(&session.key).await;
                rig.agent.set_loaded(true);
            }
            "delete" => {
                let command = rig.command(
                    &session,
                    &rig.new_request_id(),
                    CommandAction::DeleteQueued {
                        target_request_id: ids.last().expect("second").clone(),
                        expected_version: version(1),
                    },
                );
                assert!(matches!(
                    rig.ending(&sender, command).await,
                    CommandEnding::QueueChanged { .. }
                ));
            }
            _ => panic!("action"),
        }
        sync(&rig.feed, snapshot(fixture_feed_epoch()));
        rig.service.dispatch_waiting(&session.key).await;
        sync(&rig.feed, snapshot(reconnect_id()));
        rig.service.dispatch_waiting(&session.key).await;
        check_pastes(
            &rig,
            &session,
            ids.get(..if action == "delete" { 1 } else { 2 })
                .expect("retained entries"),
            if action == "delete" {
                ids.first()
            } else {
                None
            },
        )
        .await;
    }
}

pub(super) fn sender(
    epoch: TicketAuthoritySyncId,
    expires: u64,
    membership: u64,
    drive: bool,
) -> VerifiedReadPrincipal {
    bound_workspace_ticket_reader(
        person(1),
        TicketAuthorityFloors {
            organization_revision: 1,
            person_revision: 1,
        },
        ticket_binding(FIXTURE_TICKET_KID.parse().expect("key"), expires, epoch),
        vec![if drive {
            drive_grant(workspace(1), membership, 1)
        } else {
            read_grant(workspace(1), membership, 1)
        }],
    )
    .expect("sender")
}

#[tokio::test]
async fn only_a_fresh_driving_ticket_of_the_sender_renews_the_changed_membership() {
    for now in [false, true] {
        let rig = Rig::open().await;
        let (session, ids) = waiting_pastes(&rig, 2).await;
        Change::Role.apply(&rig.feed);
        rig.end_turn(&session).await;
        check_pastes(&rig, &session, &ids, None).await;
        let action = || {
            if now {
                CommandAction::SendQueuedNow {
                    target_request_id: ids.first().expect("first").clone(),
                    expected_version: version(2),
                }
            } else {
                CommandAction::ResumeQueue
            }
        };
        let reader = sender(reconnect_id(), u64::MAX, 2, false);
        let command = rig.command(&session, &rig.new_request_id(), action());
        assert_eq!(rig.submit(&reader, command).await, CommandResponse::Refused);
        check_pastes(&rig, &session, &ids, None).await;
        let driver = sender(reconnect_id(), u64::MAX, 2, true);
        let command = rig.command(&session, &rig.new_request_id(), action());
        assert!(matches!(
            rig.ending(&driver, command).await,
            CommandEnding::QueueChanged { .. }
        ));
        assert_eq!(rig.agent.prompt_calls_for(ids.first().expect("first")), 1);
        rig.end_turn(&session).await;
        assert_eq!(
            rig.agent.prompt_calls_for(ids.last().expect("second")),
            usize::from(!now)
        );
    }
}

#[tokio::test]
async fn an_hour_of_waiting_outlives_a_ticket_that_no_longer_authorizes_a_stop_or_start() {
    for reconnect in [false, true] {
        let rig = Rig::open().await;
        let session = rig.add_session("long", Some(&workspace(1))).await;
        let expiring = sender(fixture_feed_epoch(), rig.now_ms() + 60_000, 1, true);
        let busy = turn("long");
        rig.agent.begin_turn(busy.clone());
        let (id, answer) = super::stage(&rig, &expiring, &session, &two_kib_body(1)).await;
        assert!(matches!(answer, CommandEnding::Queued { .. }));
        rig.clock.advance(Duration::from_secs(3600)).expect("hour");
        for action in [interrupt(&busy), auto("immediate")] {
            let command = rig.command(&session, &rig.new_request_id(), action);
            assert_eq!(
                rig.submit(&expiring, command).await,
                CommandResponse::Refused
            );
        }
        if reconnect {
            Change::Reconnected.apply(&rig.feed);
        }
        rig.end_turn(&session).await;
        rig.service.dispatch_waiting(&session.key).await;
        assert_eq!(rig.agent.prompt_calls_for(&id), 1);
        assert_eq!(
            rig.agent.prompt_for(&id).expect("placed").text,
            two_kib_body(1)
        );
    }
}

#[tokio::test]
async fn remembered_release_uses_the_grant_at_acceptance_and_never_renews_again() {
    for changed_again in [false, true] {
        let rig = Rig::open().await;
        let (session, ids) = waiting_pastes(&rig, 2).await;
        stop(&rig, &session).await;
        Change::Role.apply(&rig.feed);
        let fresh = sender(reconnect_id(), rig.now_ms() + 60_000, 2, true);
        let command = rig.command(&session, &rig.new_request_id(), CommandAction::ResumeQueue);
        assert!(matches!(
            rig.ending(&fresh, command).await,
            CommandEnding::QueueChanged { .. }
        ));
        rig.clock.advance(Duration::from_secs(3600)).expect("hour");
        if changed_again {
            assert!(
                rig.feed
                    .receive(TicketAuthorityFeedFrame::Push(RevocationPush {
                        sync_id: reconnect_id(),
                        stream_seq: 2,
                        delta: AuthorityDelta::Floor {
                            floor: AuthorityFloor::Membership {
                                person_id: person(1),
                                workspace_id: workspace(1),
                                workspace_auth_epoch: 3,
                                reads_sessions: true,
                            }
                        },
                    }))
            );
        }
        rig.end_turn(&session).await;
        if changed_again {
            check_pastes(&rig, &session, &ids, None).await;
        } else {
            assert_eq!(rig.agent.prompt_calls_for(ids.first().expect("first")), 1);
            rig.end_turn(&session).await;
            assert_eq!(rig.agent.prompt_calls_for(ids.last().expect("second")), 1);
        }
    }
}

#[tokio::test]
async fn reconnect_after_a_named_release_keeps_previously_paused_neighbours_parked() {
    let cut = Arc::new(FeedCut::default());
    let rig = Rig::open_with_steps(cut.clone()).await;
    let (session, ids) = waiting_pastes(&rig, 2).await;
    stop(&rig, &session).await;
    rig.end_turn(&session).await;
    let target = ids.last().expect("second");
    cut.arm(&rig, CommandStep::ClaimFlushed, Change::Offline);
    let released = super::issue(
        &rig,
        &session,
        CommandAction::SendQueuedNow {
            target_request_id: target.clone(),
            expected_version: version(2),
        },
    )
    .await;
    assert!(matches!(released, CommandEnding::QueueChanged { .. }));
    check_pastes_with_runnable(&rig, &session, &ids, None, std::slice::from_ref(target)).await;
    let watches = Watches::start(&rig);
    sync(&rig.feed, snapshot(reconnect_id()));
    while rig.agent.running().is_none() {
        tokio::task::yield_now().await;
    }
    rig.end_turn(&session).await;
    check_pastes(&rig, &session, &ids, Some(target)).await;
    watches.close().await;
}

const NEW_KID: &str = "019f0000-0000-7000-8000-00000000fe06";

fn sync_after_removal(feed: &TicketAuthorityGate) {
    let mut chunk = snapshot(fixture_feed_epoch());
    chunk.ticket_keys.first_mut().expect("active key").kid = NEW_KID.parse().expect("new key");
    sync(feed, chunk);
}

#[tokio::test]
async fn retirement_before_disconnect_needs_the_senders_new_ticket_after_reconnect() {
    let rig = Rig::open().await;
    let (session, ids) = waiting_pastes(&rig, 1).await;
    let authority = rig.waiting(&session).await.remove(0).authority;
    Change::RevokedWhileAway.apply(&rig.feed);
    rig.end_turn(&session).await;
    check_pastes_with_runnable(&rig, &session, &ids, None, &ids).await;
    assert!(matches!(
        rig.gate.waiting_permission(&authority),
        WaitingPermission::Unknown { .. }
    ));
    let resume = || rig.command(&session, &rig.new_request_id(), CommandAction::ResumeQueue);
    let old = sender(fixture_feed_epoch(), u64::MAX, 1, true);
    assert_eq!(rig.submit(&old, resume()).await, CommandResponse::Refused);
    let fresh = bound_workspace_ticket_reader(
        person(1),
        TicketAuthorityFloors {
            organization_revision: 1,
            person_revision: 1,
        },
        ticket_binding(
            NEW_KID.parse().expect("key"),
            u64::MAX,
            fixture_feed_epoch(),
        ),
        vec![drive_grant(workspace(1), 1, 1)],
    )
    .expect("driver");
    assert!(matches!(
        rig.ending(&fresh, resume()).await,
        CommandEnding::QueueChanged { .. }
    ));
    check_pastes(&rig, &session, &ids, ids.first()).await;
}

#[tokio::test]
async fn revocation_before_disconnect_stays_withdrawn_after_reconnect() {
    let rig = Rig::open().await;
    let (session, ids) = waiting_pastes(&rig, 1).await;
    let authority = rig.waiting(&session).await.remove(0).authority;
    Change::Revoked.apply(&rig.feed);
    rig.feed.link_lost();
    sync_after_removal(&rig.feed);
    assert_eq!(
        rig.gate.waiting_permission(&authority),
        WaitingPermission::Withdrawn
    );
    rig.end_turn(&session).await;
    check_pastes(&rig, &session, &ids, None).await;
}
