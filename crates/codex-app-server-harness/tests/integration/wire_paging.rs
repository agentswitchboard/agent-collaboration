//! Reconnect with a lost turn/start response at the newest edge of a bounded walk.
use super::{fixture::receipt, wire_fixture::*};
use serde_json::{Value, json};
use session_event_model::{DraftItemBody, TypedItemFact};
use switchboard_harness_contracts::{
    ActivationSetup, DispatchResult, OpeningFact, ReplayCompleteness, RestoredOpening, WireOutcome,
    WorkReply,
};
use switchboard_harness_contracts::{
    AuthorizationTarget, CancelDrainStart, CancelDrainWait, LifecycleFact, ObservedRunActivity,
    ReplyAdmission, SessionObservation, TurnMembership,
};

#[derive(Clone, Copy)]
pub(super) enum Cap {
    Rows,
    Bytes,
    Pages,
}

impl Cap {
    fn calls(self) -> usize {
        match self {
            Self::Rows => 373, // 372 full pages, then four retained rows.
            Self::Bytes => 3,  // Two 6 MiB rows fit, the third cannot.
            Self::Pages => 384,
        }
    }
}

async fn walk(peer: &mut Peer, cap: Cap, headers: bool, client: &Value, salt: u8) {
    let method = if headers {
        "thread/turns/list"
    } else {
        "thread/items/list"
    };
    for page in 0..cap.calls() {
        let request = peer.read(method).await;
        assert_eq!(request["params"]["sortDirection"], "desc");
        assert_eq!(request["params"]["limit"], 11);
        if page > 0 {
            assert_eq!(request["params"]["cursor"], format!("older-{page}"));
        }
        let mut rows = Vec::new();
        if page == 0 {
            if headers {
                rows.push(active());
            } else {
                rows.push(json!({"turnId":native(),"item":{"type":"agentMessage","id":"reply","text":"recent"}}));
                rows.push(json!({"turnId":native(),"item":{"type":"userMessage","id":"prompt","clientId":client,"content":[{"type":"text","text":"input-1"}]}}));
            }
        }
        let older = match cap {
            Cap::Rows => 11 - rows.len(),
            Cap::Bytes | Cap::Pages => 1,
        };
        for index in 0..older {
            let id = format!("old-{salt}-{page}-{index}");
            let padding = if matches!(cap, Cap::Bytes) {
                "x".repeat(6 * 1024 * 1024)
            } else {
                String::new()
            };
            rows.push(if headers {
                json!({"id":id,"status":"completed","padding":padding})
            } else {
                json!({"turnId":format!("old-{salt}-{page}-0"),"item":{"type":"agentMessage","id":id,"text":padding}})
            });
        }
        peer.send(json!({"id":request["id"],"result":{"data":rows,"nextCursor":format!("older-{}",page+1)}})).await;
    }
}

pub(super) async fn recover_newest_turn(cap: Cap, salt: u8) {
    let mut rig = Rig::new();
    let mut peer = rig.create().await;
    let primary = rig.offer(1, false);
    let start = peer.read("turn/start").await;
    drop(peer);
    let mut next = rig.reconnect().await;
    let client = &start["params"]["clientUserMessageId"];
    assert!(client.is_string());
    walk(&mut next, cap, true, client, salt).await;
    walk(&mut next, cap, false, client, salt).await;
    // The final page still has a cursor. The next request must switch to skill discovery.
    next.empty_skills().await;
    next.fence().await;
    next.send(completion()).await;
    assert!(matches!(primary.await.unwrap(), WorkReply::Dispatch(
        DispatchResult::PromptFinished { outcome: WireOutcome::Confirmed(done), .. }
    ) if done.response == "recent"));
    next.fence().await;
    rig.finish().await;
}

#[tokio::test]
async fn active_turn_and_client_id_survive_both_row_caps() {
    recover_newest_turn(Cap::Rows, 1).await;
}
#[tokio::test]
async fn active_turn_and_client_id_survive_both_byte_caps() {
    recover_newest_turn(Cap::Bytes, 2).await;
}
#[tokio::test]
async fn active_turn_and_client_id_survive_both_page_caps() {
    recover_newest_turn(Cap::Pages, 3).await;
}

#[tokio::test]
async fn missing_client_id_in_a_truncated_running_turn_reports_the_gap_and_allows_stop() {
    let mut rig = Rig::new();
    let mut peer = rig.create().await;
    let primary = rig.offer(1, false);
    let start = peer.read("turn/start").await;
    let client = &start["params"]["clientUserMessageId"];
    assert!(client.is_string());
    drop(peer);
    let mut next = rig.reconnect().await;
    send_truncated_active_turn(&mut next, client).await;
    next.empty_skills().await;
    next.fence().await;
    assert!(matches!(
        primary.await.unwrap(),
        WorkReply::Dispatch(DispatchResult::PromptFinished {
            outcome: WireOutcome::Unknown,
            ..
        })
    ));
    let mut notices = Vec::new();
    let mut running = 0;
    let mut requested = None;
    while let Ok(event) = rig.observations.try_recv() {
        match event {
            LifecycleFact::ObservedActivity {
                activity: ObservedRunActivity::Running,
                ..
            } => running += 1,
            LifecycleFact::ObservedTurnLeaseRequested { turn, .. } => {
                assert!(requested.replace(turn).is_none())
            }
            LifecycleFact::StreamFlush { observations, .. } => {
                for observation in observations {
                    if let SessionObservation::Item(TypedItemFact::Drafted {
                        body:
                            DraftItemBody::Session(switchboard_session_payloads::SessionBody::Notice {
                                text,
                            }),
                        ..
                    }) = observation
                    {
                        notices.push(text);
                    }
                }
            }
            _ => panic!("unexpected event during active turn recovery"),
        }
    }
    assert_eq!(running, 1);
    assert_eq!(notices, ["Older parts of this turn are not shown."]);
    // The owner ends its unconfirmed prompt and leases the observed turn separately.
    rig.binding.set_scope(TurnMembership::End {
        run: generation(),
        turn: turn(),
    });
    let observed = requested.unwrap();
    rig.observe_as(observed);
    let cancel = auth(2, AuthorizationTarget::ExistingTurn { turn: observed });
    let (reply, drained) = receipt();
    let mut slot = Some(reply);
    assert_eq!(
        rig.binding.begin_cancel(
            cancel.clone(),
            &mut || ReplyAdmission::Reserved(slot.take().unwrap()),
            Box::pin(std::future::pending())
        ),
        CancelDrainStart::Waiting
    );
    assert_eq!(
        drained.await.unwrap(),
        WorkReply::Dispatch(DispatchResult::CancelDrainFinished(cancel.clone()))
    );
    assert!(matches!(
        rig.binding.send_cancel(cancel, CancelDrainWait::Drained),
        DispatchResult::CancelTaken { .. }
    ));
    let interrupt = next.answer("turn/interrupt", json!({})).await;
    assert_eq!(interrupt["turnId"], native());
    assert_eq!(interrupt["threadId"], thread());
    let mut ended = completion();
    ended["params"]["turn"]["status"] = json!("interrupted");
    next.send(ended).await;
    next.fence().await;
    assert!(matches!(
        rig.observations.try_recv(),
        Ok(LifecycleFact::ObservedActivity {
            activity: ObservedRunActivity::Idle,
            ..
        })
    ));
    rig.finish().await;
}

async fn send_truncated_active_turn(next: &mut Peer, client: &Value) {
    next.answer(
        "thread/turns/list",
        json!({"data":[active()],"nextCursor":null}),
    )
    .await;
    // The final row in descending order is the original prompt, one past the cap.
    for page in 0..373 {
        let mut data = (page * 11..((page + 1) * 11).min(4096))
            .map(|n| {
                json!({
                    "turnId":native(), "completedAtMs":1,
                    "item":{"type":"agentMessage","id":format!("reply-{n}"),"text":"part"}
                })
            })
            .collect::<Vec<_>>();
        let cursor = if page == 372 {
            data.push(json!({"turnId":native(),"item":{"type":"userMessage","id":"prompt","clientId":client,"content":[{"type":"text","text":"input-1"}]}}));
            Value::Null
        } else {
            json!(format!("older-{}", page + 1))
        };
        let params = next
            .answer(
                "thread/items/list",
                json!({"data":data,"nextCursor":cursor}),
            )
            .await;
        assert_eq!(params["sortDirection"], "desc");
    }
}

#[tokio::test]
async fn load_reports_skipped_prompt_once_in_replay_before_the_retained_items() {
    let mut rig = Rig::new();
    let opened = rig.open(true);
    let mut peer = rig.accept().await;
    peer.resume().await;
    send_truncated_active_turn(&mut peer, &json!("other-client")).await;
    let OpeningFact::Restored {
        run,
        opening: RestoredOpening::Loaded { replay, .. },
    } = opened.await.unwrap()
    else {
        panic!("missing replay")
    };
    assert!(
        matches!(replay,ReplayCompleteness::Incomplete{skipped_updates} if skipped_updates.get() == 1)
    );
    let Some(LifecycleFact::Replay { history, .. }) = rig.observations.recv().await else {
        panic!("missing items")
    };
    assert_eq!(history.len(), 2 * (4096 + 1));
    assert!(
        matches!(history.first(),Some(SessionObservation::Item(TypedItemFact::Drafted {
        body: DraftItemBody::Session(switchboard_session_payloads::SessionBody::Notice {text}),..
    })) if text == "Older parts of this turn are not shown.")
    );
    rig.activate(&mut peer, ActivationSetup::Restored(run))
        .await;
    peer.fence().await;
    assert!(matches!(
        rig.observations.try_recv(),
        Ok(LifecycleFact::ObservedActivity {
            activity: ObservedRunActivity::Running,
            ..
        })
    ));
    rig.requested_turn().await;
    assert!(rig.observations.try_recv().is_err());
    rig.finish().await;
}
