//! Prepared addressed endings remain subject to the release barrier.
use super::*;

/// One workspace's sessions whose next read ends with an addressed ending: an item too large
/// for a small page, a pin never issued, and an attachment that moved.
struct EndingSessions {
    large: TestSession,
    moved_from: SessionReadAddress,
}

impl EndingSessions {
    async fn prepare(rig: &Rig, workspace_id: &WorkspaceId, tag: &str) -> Self {
        let large = rig
            .add_session(&format!("large-{tag}"), Some(workspace_id), true)
            .await;
        rig.save(&large, finished("big", 1, &"y".repeat(4_000)))
            .await;
        let moved = rig
            .add_session(&format!("moved-{tag}"), Some(workspace_id), true)
            .await;
        rig.save(&moved, finished("one", 1, "one")).await;
        rig.directory.move_attachment(&moved.address.session_id);
        Self {
            large,
            moved_from: moved.address,
        }
    }

    /// Each read admitted and its addressed ending prepared, waiting at the release barrier.
    fn spawn(
        &self,
        connection: &Arc<ReadConnection>,
        reader: &VerifiedReadPrincipal,
    ) -> Vec<(&'static str, tokio::task::JoinHandle<PageResponse>)> {
        let never_issued: PinId = "01a22cde-9655-7901-9dfd-3bd58f3b8888"
            .parse()
            .expect("pin id");
        [
            (
                "pin gone",
                self.large.address.clone(),
                PageSelector::OlderThan {
                    pin_id: never_issued,
                    before: ItemOrder::from(10),
                },
            ),
            (
                "item too large",
                self.large.address.clone(),
                PageSelector::Newest,
            ),
            (
                "attachment moved",
                self.moved_from.clone(),
                PageSelector::Newest,
            ),
        ]
        .into_iter()
        .map(|(what, address, selector)| {
            let (connection, reader) = (Arc::clone(connection), reader.clone());
            let request = PageRequest {
                side_lease_id: None,
                address,
                selector,
                limit: limit(5),
                max_bytes: limit(1_000),
                read_version: ReadContractVersion::SERVED,
            };
            (
                what,
                tokio::spawn(async move { connection.page(&reader, request).await }),
            )
        })
        .collect()
    }
}

/// Which addressed ending a reply is, by the names `EndingSessions::spawn` uses.
fn ending_named(reply: &PageResponse) -> &'static str {
    match reply {
        SessionCallResponse::Ending {
            ending: SessionReadEnding::Refused,
        } => "refused",
        SessionCallResponse::Ending {
            ending:
                SessionReadEnding::Authorized {
                    ending: AuthorizedSessionEnding::StartAgain { reason, .. },
                },
        } => match reason {
            StartAgainReason::PinExpired => "pin gone",
            StartAgainReason::AttachmentChanged => "attachment moved",
            _ => "another start again",
        },
        SessionCallResponse::TargetError {
            error: SessionTargetError::ItemTooLarge { .. },
            ..
        } => "item too large",
        _ => "something else",
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn prepared_addressed_endings_are_refused_after_an_advance_and_sent_otherwise() {
    let rig = Rig::open().await;
    let (a, b) = (workspace(1), workspace(2));
    let reader = ticket_reader(person(2), &[&a, &b]);
    let in_a = EndingSessions::prepare(&rig, &a, "a").await;
    let in_b = EndingSessions::prepare(&rig, &b, "b").await;
    let connection = Arc::new(rig.connect());

    let held = rig.gate.release_hold().hold().await;
    let a_replies = in_a.spawn(&connection, &reader);
    let b_replies = in_b.spawn(&connection, &reader);
    // Wait until each reply is either held at the barrier or already answered: one answered
    // without waiting there bypassed the release check.
    loop {
        let waiting = rig.gate.release_hold().waiting();
        let answered = a_replies
            .iter()
            .chain(&b_replies)
            .filter(|(_, reply)| reply.is_finished())
            .count();
        if waiting + answered >= 6 {
            assert_eq!(
                (waiting, answered),
                (6, 0),
                "every prepared ending waits at the release barrier"
            );
            break;
        }
        tokio::task::yield_now().await;
    }
    rig.gate.advance_workspace_auth_epoch(&person(2), &a, 2);
    drop(held);

    for (what, reply) in a_replies {
        assert_eq!(
            reply.await.expect("task"),
            refused(),
            "A's prepared \"{what}\" ending, released after A's advance, is the one refusal"
        );
    }
    for (what, reply) in b_replies {
        let reply = reply.await.expect("task");
        assert_eq!(
            ending_named(&reply),
            what,
            "B's prepared ending is sent as it was: {reply:?}"
        );
    }
}

#[tokio::test]
async fn an_addressed_deadline_ending_after_an_advance_is_refused() {
    let rig = Rig::open().await;
    let (a, b) = (workspace(1), workspace(2));
    let reader = ticket_reader(person(2), &[&a, &b]);
    let in_a = rig.add_session("in-a", Some(&a), true).await;
    let in_b = rig.add_session("in-b", Some(&b), true).await;
    let connection = Arc::new(rig.connect());
    let inspect = |session: &TestSession| {
        let (connection, reader, address) = (
            Arc::clone(&connection),
            reader.clone(),
            session.address.clone(),
        );
        tokio::spawn(async move {
            connection
                .inspect(
                    &reader,
                    InspectRequest {
                        side_lease_id: None,
                        address,
                        read_version: ReadContractVersion::SERVED,
                    },
                )
                .await
        })
    };

    // Both calls are admitted and held at release; A's authority advances; then both run out
    // of time.
    let held = rig.gate.release_hold().hold().await;
    let (reply_a, reply_b) = (inspect(&in_a), inspect(&in_b));
    rig.gate.release_hold().until_waiting(2).await;
    rig.gate.advance_workspace_auth_epoch(&person(2), &a, 2);
    rig.clock.advance(Duration::from_secs(11)).expect("advance");

    assert_eq!(
        reply_a.await.expect("task"),
        refused(),
        "A's deadline ending is not sent under the advanced authority"
    );
    assert_eq!(
        reply_b.await.expect("task"),
        SessionCallResponse::Ending {
            ending: SessionReadEnding::Authorized {
                ending: AuthorizedSessionEnding::CancelledOrTimedOut {
                    address: in_b.address.clone(),
                },
            },
        },
        "B's deadline ending is sent"
    );
    drop(held);
}
