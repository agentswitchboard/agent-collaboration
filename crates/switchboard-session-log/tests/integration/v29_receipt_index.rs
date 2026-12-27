//! V29's log half: a command's receipts are numbered events, the indexes beside them change in
//! the same save and always equal what the events alone rebuild (R71, R80), the log refuses a
//! second record or a second claim for one request (R60, R61), receipts are never searched,
//! the body store keeps a body until its prompt ends unplaced (R78), and a restart pauses every
//! waiting prompt once (D35).

use hegel::generators as gs;
use switchboard_session_log::{
    AdmittedPart, AdmittedPrompt, BodyBlobInput, BodyBlobRead, CommandEvent, CommandReceipt,
    PromptVerb, QueuePauseReason, QueuedAuthority, QueuedTicket, QueuedWorkspace, ReceiptAction,
    SearchReadScope, SessionLogEventPayload, SessionLogEventRefusal, SessionLogGroupMember,
    SessionLogKey, SessionLogMemberOutcome, SessionLogStore, WaitingEntryChange, WaitingState,
};
use switchboard_session_payloads::{CommandReceiptState, CommandRefusalCode};

use crate::session_log_fixtures::{AT_MS, add_session, event_with_request, open_store};

const SENDER: &str = "019f0000-0000-7000-8000-0000000000aa";

pub(crate) fn request(index: u32) -> String {
    format!("019f0000-0000-7000-8000-{index:012x}")
}

pub(crate) fn receipt(text: &str) -> CommandReceipt {
    CommandReceipt {
        sender: SENDER.parse().expect("sender"),
        content_sha256: "a".repeat(64).parse().expect("digest"),
        action: ReceiptAction::Prompt {
            prompt: AdmittedPrompt {
                verb: PromptVerb::Queue,
                model: None,
                mode: None,
                parts: vec![AdmittedPart::Text {
                    text: text.to_owned(),
                }],
                display_alias: Some("row".to_owned()),
                sender_sequence: None,
                expires_at_ms: u64::MAX,
            },
        },
    }
}

/// The authority a queued prompt was admitted under: identifiers and counters only.
pub(crate) fn authority() -> QueuedAuthority {
    QueuedAuthority {
        person_id: SENDER.parse().expect("sender"),
        ticket: Some(QueuedTicket {
            organization_revision: 4,
            person_revision: 7,
            signing_key_id: "019f0000-0000-7000-8000-0000000000bb".parse().expect("kid"),
            expires_at_ms: 9_000,
        }),
        workspaces: vec![QueuedWorkspace {
            workspace_id: "019f0000-0000-7000-8000-0000000000cc"
                .parse()
                .expect("workspace"),
            workspace_auth_epoch: 2,
            allowance_generation: 3,
        }],
    }
}

pub(crate) fn command(command: CommandEvent) -> SessionLogEventPayload {
    SessionLogEventPayload::Command { command }
}

/// Saves one event under `request_id` and returns how the log answered it.
pub(crate) async fn save(
    store: &mut SessionLogStore,
    key: &SessionLogKey,
    request_id: &str,
    payload: SessionLogEventPayload,
) -> Result<u64, SessionLogEventRefusal> {
    let event = event_with_request(store, request_id, payload);
    let outcomes = store
        .commit_group(
            &[SessionLogGroupMember::Events {
                session_key: key.clone(),
                events: vec![event],
            }],
            AT_MS,
        )
        .await
        .expect("commit");
    match outcomes.into_iter().next() {
        Some(SessionLogMemberOutcome::EventsSaved { events, .. }) => {
            Ok(events.first().expect("one event").event_number)
        }
        Some(SessionLogMemberOutcome::EventsRefused(refusal)) => Err(refusal),
        other => panic!("unexpected outcome {other:?}"),
    }
}

async fn waiting(
    store: &mut SessionLogStore,
    key: &SessionLogKey,
) -> Vec<(String, u32, WaitingState)> {
    store
        .waiting_prompts(key)
        .await
        .expect("waiting")
        .entries
        .into_iter()
        .map(|entry| (entry.request_id.to_string(), entry.version, entry.state))
        .collect()
}

async fn rebuilt(
    store: &mut SessionLogStore,
    key: &SessionLogKey,
) -> Vec<(String, u32, WaitingState)> {
    store
        .rebuild_waiting_prompts_from_log(key)
        .await
        .expect("rebuild")
        .into_iter()
        .map(|entry| (entry.request_id.to_string(), entry.version, entry.state))
        .collect()
}

#[tokio::test]
async fn a_request_opens_its_record_once_and_is_claimed_once() {
    let folder = tempfile::tempdir().expect("temp folder");
    let mut store = open_store(folder.path()).await;
    let key = add_session(&mut store, "once").await;
    let first = request(1);
    let received = command(CommandEvent::Received {
        receipt: receipt("go"),
    });
    assert_eq!(
        save(&mut store, &key, &first, received.clone()).await,
        Ok(1)
    );
    assert_eq!(
        save(&mut store, &key, &first, received).await,
        Err(SessionLogEventRefusal::RequestOnRecord),
        "a request id opens its record once (R60)"
    );
    let claim = command(CommandEvent::Claimed {
        turn_id: Some("turn-1".parse().expect("turn")),
        admission_id: "admission-1".into(),
    });
    assert_eq!(save(&mut store, &key, &first, claim.clone()).await, Ok(2));
    assert_eq!(
        save(&mut store, &key, &first, claim).await,
        Err(SessionLogEventRefusal::NotClaimable),
        "a claimed request is never claimed again (R61)"
    );
    assert_eq!(
        save(
            &mut store,
            &key,
            &request(9),
            command(CommandEvent::SeenAtAgent)
        )
        .await,
        Err(SessionLogEventRefusal::RequestNotOnRecord)
    );
    let stored = store
        .receipt(&key, &first)
        .await
        .expect("receipt")
        .expect("on record");
    assert_eq!(stored.state, CommandReceiptState::Claimed);
    assert_eq!(
        (stored.receipt_event_number, stored.latest_event_number),
        (1, 2)
    );
    assert_eq!(stored.turn_id.as_deref(), Some("turn-1"));
}

#[tokio::test]
async fn a_receipt_its_sender_and_a_queued_prompt_are_never_found_by_search() {
    let folder = tempfile::tempdir().expect("temp folder");
    let mut store = open_store(folder.path()).await;
    let key = add_session(&mut store, "unsearched").await;
    save(
        &mut store,
        &key,
        &request(1),
        command(CommandEvent::Queued {
            waiting_reason: None,
            receipt: receipt("narwhal waits in the queue"),
            queue_order: 1,
            state: WaitingState::Queued,
            authority: authority(),
        }),
    )
    .await
    .expect("queued");
    for word in ["narwhal", "019f0000", "row"] {
        let hits = store
            .search(
                word,
                &SearchReadScope::LocalOnlyAndWorkspaces(Vec::new()),
                10,
            )
            .await
            .expect("search");
        assert!(hits.is_empty(), "{word}: {hits:?}");
    }
}

#[tokio::test]
async fn a_body_is_read_by_range_released_after_its_prompt_ends_and_swept_when_unnamed() {
    let folder = tempfile::tempdir().expect("temp folder");
    let mut store = open_store(folder.path()).await;
    let key = add_session(&mut store, "bodies").await;
    let other = add_session(&mut store, "other").await;
    let blob = |index: u32, request_id: &str| BodyBlobInput {
        blob_id: request(100 + index).parse().expect("blob id"),
        session_key: key.clone(),
        request_id: request_id.to_owned(),
        sha256_hex: "b".repeat(64).parse().expect("digest"),
        media_type: "text/plain".into(),
        name: "paste.txt".into(),
        is_text: true,
        body: b"0123456789".to_vec(),
    };
    let named = blob(1, &request(1));
    let unnamed = blob(2, &request(2));
    assert!(store.write_body_blob(&named, AT_MS).await.expect("write"));
    assert!(store.write_body_blob(&unnamed, AT_MS).await.expect("write"));
    assert_eq!(
        store
            .read_body_blob(&key, &named.blob_id, 3, Some(4))
            .await
            .expect("range"),
        BodyBlobRead::Bytes {
            total_bytes: 10,
            bytes: b"3456".to_vec()
        }
    );
    assert_eq!(
        store
            .read_body_blob(&other, &named.blob_id, 0, None)
            .await
            .expect("other session"),
        BodyBlobRead::NotFound,
        "another session's body is not found"
    );
    // The named body's prompt is queued, then cancelled before it is placed.
    save(
        &mut store,
        &key,
        &request(1),
        command(CommandEvent::Queued {
            waiting_reason: None,
            receipt: receipt("long"),
            queue_order: 1,
            state: WaitingState::Queued,
            authority: authority(),
        }),
    )
    .await
    .expect("queued");
    save(
        &mut store,
        &key,
        &request(3),
        command(CommandEvent::Received {
            receipt: CommandReceipt {
                action: ReceiptAction::QueueChange {
                    target_request_id: request(1).parse().expect("target"),
                    expected_version: 1,
                    change: switchboard_session_log::QueueChangeKind::Delete,
                },
                ..receipt("delete")
            },
        }),
    )
    .await
    .expect("delete received");
    save(
        &mut store,
        &key,
        &request(3),
        command(CommandEvent::EntryChanged {
            target_request_id: request(1).parse().expect("target"),
            change: WaitingEntryChange::Cancelled,
        }),
    )
    .await
    .expect("cancelled");
    let report = store.repair_open_work(AT_MS).await.expect("repair");
    assert_eq!(
        report.bodies.removed_unnamed, 1,
        "the unnamed stage body is swept"
    );
    assert_eq!(
        report.bodies.released_ended, 1,
        "the cancelled prompt's body is released"
    );
    assert_eq!(
        store
            .read_body_blob(&key, &named.blob_id, 0, None)
            .await
            .expect("released"),
        BodyBlobRead::Released
    );
    assert_eq!(
        store
            .read_body_blob(&key, &unnamed.blob_id, 0, None)
            .await
            .expect("swept"),
        BodyBlobRead::NotFound
    );
}

#[tokio::test]
async fn a_restart_pauses_waiting_prompts_once_and_never_requeues_a_claim() {
    let folder = tempfile::tempdir().expect("temp folder");
    let mut store = open_store(folder.path()).await;
    let key = add_session(&mut store, "restart").await;
    for index in 1..=3 {
        save(
            &mut store,
            &key,
            &request(index),
            command(CommandEvent::Queued {
                waiting_reason: None,
                receipt: receipt("wait"),
                queue_order: index,
                state: WaitingState::Queued,
                authority: authority(),
            }),
        )
        .await
        .expect("queued");
    }
    save(
        &mut store,
        &key,
        &request(1),
        command(CommandEvent::Claimed {
            turn_id: None,
            admission_id: "a".into(),
        }),
    )
    .await
    .expect("claimed");
    let first = store.repair_open_work(AT_MS).await.expect("repair");
    assert_eq!(first.paused_sessions, 1);
    let expected = vec![
        (request(1), 5, WaitingState::Paused),
        (request(2), 2, WaitingState::Paused),
        (request(3), 2, WaitingState::Paused),
    ];
    assert_eq!(waiting(&mut store, &key).await, expected);
    assert_eq!(rebuilt(&mut store, &key).await, expected);
    // D35/R70: each paused entry still carries the authority it was admitted under, from the
    // index and from the events alone, so the check at effect can run after the restart.
    for entries in [
        store.waiting_prompts(&key).await.expect("waiting").entries,
        store
            .rebuild_waiting_prompts_from_log(&key)
            .await
            .expect("rebuild"),
    ] {
        assert_eq!(entries.len(), 3);
        assert_eq!(
            entries[0].hold_reason,
            Some(switchboard_session_payloads::WaitingReason::MayHaveBeenSent)
        );
        assert!(entries.iter().all(|entry| entry.authority == authority()));
    }
    let second = store.repair_open_work(AT_MS).await.expect("second repair");
    assert_eq!(
        second.paused_sessions, 0,
        "a second repair writes nothing more"
    );
    assert_eq!(waiting(&mut store, &key).await, expected);
    let stored = store
        .receipt(&key, &request(1))
        .await
        .expect("receipt")
        .expect("on record");
    assert_eq!(
        stored.state,
        CommandReceiptState::Claimed,
        "a claim remains uncertain while its text can be taken back"
    );
    let placement = command(CommandEvent::Placed {
        turn_id: "confirmed".parse().unwrap(),
        item_id: "placed-later".parse().unwrap(),
    });
    save(&mut store, &key, &request(1), placement)
        .await
        .expect("later confirmation");
    assert_eq!(waiting(&mut store, &key).await, expected[1..]);
    assert_eq!(rebuilt(&mut store, &key).await, expected[1..]);
    assert_eq!(
        save(
            &mut store,
            &key,
            "",
            command(CommandEvent::QueuePaused {
                waiting_reason: None,
                reason: QueuePauseReason::UserInterrupt
            })
        )
        .await
        .map(|_| ()),
        Ok(())
    );
}

/// One generated step against the waiting list.
#[derive(Clone, Copy, Debug)]
enum Step {
    Queue(bool),
    Claim(usize),
    Cancel(usize),
    Release(usize),
    Pause,
    Resume,
    Refuse(usize),
}

/// The command events the property saves, counted only once the log saved them.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum SavedKind {
    QueuedWaiting,
    QueuedPaused,
    Claimed,
    Cancelled,
    Released,
    QueuePaused,
    QueueResumed,
    Refused,
}

const SAVED_KINDS: [SavedKind; 8] = [
    SavedKind::QueuedWaiting,
    SavedKind::QueuedPaused,
    SavedKind::Claimed,
    SavedKind::Cancelled,
    SavedKind::Released,
    SavedKind::QueuePaused,
    SavedKind::QueueResumed,
    SavedKind::Refused,
];

#[derive(Default)]
struct KindReach(std::sync::Mutex<std::collections::BTreeMap<SavedKind, u64>>);

impl KindReach {
    fn saved(&self, kind: SavedKind) {
        *self.0.lock().expect("reach").entry(kind).or_default() += 1;
    }

    fn counts(&self) -> std::collections::BTreeMap<SavedKind, u64> {
        let reached = self.0.lock().expect("reach");
        SAVED_KINDS
            .iter()
            .map(|kind| (*kind, reached.get(kind).copied().unwrap_or_default()))
            .collect()
    }
}

#[test]
fn the_waiting_index_always_equals_the_list_the_events_alone_rebuild() {
    let reach = KindReach::default();
    use std::hash::{BuildHasher, RandomState};
    let seed = RandomState::new().hash_one("V29 index");
    eprintln!("V29 index seed={seed:#x}");
    for (part, cases, required) in [(0, 52, false), (1, 8, true)] {
        let key = if required {
            format!("{}::index_campaign::removals", module_path!())
        } else {
            format!("{}::index_campaign", module_path!())
        };
        hegel::Hegel::new(|case| index_campaign(case, &reach, required))
            .settings(
                hegel::Settings::new()
                    .test_cases(cases)
                    .seed(Some(seed ^ part))
                    .database_key(key),
            )
            .run();
    }
    let counts = reach.counts();
    eprintln!("V29 index campaign reachability: {counts:?}");
    for (kind, saved) in &counts {
        assert!(*saved >= 5, "too few saves of {kind:?}: {counts:?}");
    }
}

fn index_campaign(case: hegel::TestCase, reach: &KindReach, required: bool) {
    // Each removal needs its own queued target. Release and pause can
    // appear anywhere before all three targets leave the list.
    let mut steps = Vec::new();
    if required {
        let mut waiting = vec![
            Step::Queue(true),
            Step::Queue(false),
            Step::Queue(case.draw(gs::booleans())),
        ];
        let pick = || case.draw(gs::integers::<usize>().max_value(8));
        let mut edits = vec![Step::Release(pick()), Step::Pause, Step::Resume];
        let mut removals = vec![
            Step::Claim(pick()),
            Step::Cancel(pick()),
            Step::Refuse(pick()),
        ];
        for group in [&mut waiting, &mut edits, &mut removals] {
            while !group.is_empty() {
                let index = case.draw(gs::integers::<usize>().max_value(group.len() - 1));
                steps.push(group.remove(index));
            }
        }
    }
    let length = case.draw(gs::integers::<usize>().min_value(steps.len()).max_value(24));
    steps.extend((steps.len()..length).map(
        |_| match case.draw(gs::integers::<u8>().max_value(6)) {
            0 => Step::Queue(case.draw(gs::booleans())),
            1 => Step::Claim(case.draw(gs::integers::<usize>().max_value(8))),
            2 => Step::Cancel(case.draw(gs::integers::<usize>().max_value(8))),
            3 => Step::Release(case.draw(gs::integers::<usize>().max_value(8))),
            4 => Step::Pause,
            5 => Step::Resume,
            _ => Step::Refuse(case.draw(gs::integers::<usize>().max_value(8))),
        },
    ));
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    runtime.block_on(async {
        let folder = tempfile::tempdir().expect("temp folder");
        let mut store = open_store(folder.path()).await;
        let key = add_session(&mut store, "generated").await;
        // Reuse the checked index from the previous step to select a target.
        let mut current = waiting(&mut store, &key).await;
        for (next, step) in (1_u32..).zip(steps) {
            let pick = |index: usize| {
                current
                    .get(index % current.len().max(1))
                    .map(|(id, _, _)| id.clone())
            };
            let actor = request(10_000 + next);
            let kind = match step {
                Step::Queue(true) => Some(SavedKind::QueuedPaused),
                Step::Queue(false) => Some(SavedKind::QueuedWaiting),
                Step::Claim(index) => pick(index).map(|_| SavedKind::Claimed),
                Step::Cancel(index) => pick(index).map(|_| SavedKind::Cancelled),
                Step::Release(index) => pick(index).map(|_| SavedKind::Released),
                Step::Pause => Some(SavedKind::QueuePaused),
                Step::Resume => Some(SavedKind::QueueResumed),
                Step::Refuse(index) => pick(index).map(|_| SavedKind::Refused),
            };
            let result = match step {
                Step::Queue(paused) => {
                    let id = request(next);
                    let order = store.next_queue_order(&key).await.expect("order");
                    save(
                        &mut store,
                        &key,
                        &id,
                        command(CommandEvent::Queued {
                            waiting_reason: None,
                            receipt: receipt("generated"),
                            queue_order: order,
                            state: if paused {
                                WaitingState::Paused
                            } else {
                                WaitingState::Queued
                            },
                            authority: authority(),
                        }),
                    )
                    .await
                }
                Step::Claim(index) => match pick(index) {
                    Some(id) => {
                        save(
                            &mut store,
                            &key,
                            &id,
                            command(CommandEvent::Claimed {
                                turn_id: None,
                                admission_id: "a".into(),
                            }),
                        )
                        .await
                    }
                    None => Ok(0),
                },
                Step::Cancel(index) | Step::Release(index) => match pick(index) {
                    Some(id) => {
                        save(
                            &mut store,
                            &key,
                            &actor,
                            command(CommandEvent::Received {
                                receipt: receipt("change"),
                            }),
                        )
                        .await
                        .expect("change received");
                        save(
                            &mut store,
                            &key,
                            &actor,
                            command(CommandEvent::EntryChanged {
                                target_request_id: id.parse().expect("target"),
                                change: if matches!(step, Step::Cancel(_)) {
                                    WaitingEntryChange::Cancelled
                                } else {
                                    WaitingEntryChange::Released
                                },
                            }),
                        )
                        .await
                    }
                    None => Ok(0),
                },
                Step::Pause => {
                    save(
                        &mut store,
                        &key,
                        "",
                        command(CommandEvent::QueuePaused {
                            waiting_reason: None,
                            reason: QueuePauseReason::UserInterrupt,
                        }),
                    )
                    .await
                }
                Step::Resume => {
                    save(
                        &mut store,
                        &key,
                        &actor,
                        command(CommandEvent::Received {
                            receipt: receipt("resume"),
                        }),
                    )
                    .await
                    .expect("resume received");
                    save(
                        &mut store,
                        &key,
                        &actor,
                        command(CommandEvent::QueueResumed),
                    )
                    .await
                }
                Step::Refuse(index) => match pick(index) {
                    Some(id) => {
                        save(
                            &mut store,
                            &key,
                            &id,
                            command(CommandEvent::Refused {
                                sender: SENDER.parse().expect("sender"),
                                content_sha256: "a".repeat(64).parse().expect("digest"),
                                reason: CommandRefusalCode::PermissionWithdrawn,
                            }),
                        )
                        .await
                    }
                    None => Ok(0),
                },
            };
            assert!(result.is_ok(), "{step:?}: {result:?}");
            current = waiting(&mut store, &key).await;
            assert_eq!(current, rebuilt(&mut store, &key).await, "after {step:?}");
            if let Some(kind) = kind {
                reach.saved(kind);
            }
        }
    });
}
