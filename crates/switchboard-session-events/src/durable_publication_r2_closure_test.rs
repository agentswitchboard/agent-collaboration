//! Independent Review R2 closure proofs (`F1`–`F5`, plus `G1` leading-cancel reconciliation):
//! failed-predecessor refusal (`F1`), `TypedItemView` allocator rollback (`F2`), fixed identity
//! across running-turn rebase (`F3`), post-plan/pre-submit cancellation (`F4`/`G1`), and
//! per-session `StageQueue` + incarnation fence (`F5`).

use session_event_model::{ItemCorrelation, ItemFamily, SessionState, SourceItemKey};
use switchboard_session_log::{SessionLogEventPayload, TurnEndOutcome};
use switchboard_session_payloads::{AssistantBody, GroupPlace, Item, ItemBody};

use super::{
    baseline,
    closure::{ClosureFixture, wait_gate},
    ended, fixed_v7,
    recovery::{completed, drafted, finished, named, reply, saved_payload_kinds},
    started,
};
use crate::{
    DurablePublicationOutcome, DurablePublisher,
    owner_inbox::{
        HubHistoryAvailability, HubPublicationBaseline, HubPublicationStamp, InboxAppliedState,
    },
};

pub(super) fn local(family: ItemFamily, handle: u64) -> ItemCorrelation {
    ItemCorrelation {
        family,
        source_key: SourceItemKey::LocalHandle(handle),
    }
}

pub(super) fn running_baseline(turn_id: &str) -> HubPublicationBaseline {
    HubPublicationBaseline {
        state: SessionState::Running,
        turn_running: true,
        active_turn_id: Some(turn_id.to_owned()),
        history: HubHistoryAvailability::Unavailable,
        ..baseline()
    }
}

pub(super) async fn assistant_texts(fixture: &ClosureFixture) -> Vec<String> {
    fixture
        .hub
        .typed_items_snapshot_live(&fixture.session)
        .await
        .expect("snapshot")
        .items
        .into_iter()
        .filter_map(|item| match item.body {
            ItemBody::Assistant {
                body: AssistantBody::Message { text },
                ..
            } => Some(text.text().to_owned()),
            _ => None,
        })
        .collect()
}

fn item_group(item: &Item) -> Option<&GroupPlace> {
    match &item.body {
        ItemBody::Assistant { group, .. } => Some(group),
        _ => None,
    }
}

/// F1 (negative control): when a predecessor genuinely fails (log refusal), the successor at the
/// skipped stamp must NOT be falsely reported `Shown` (inbox preserves out-of-sequence refusal).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn f1_failed_predecessor_preserves_out_of_sequence_refusal_for_successor() {
    let fixture = ClosureFixture::new(200).await;
    fixture.rebase_and_start("turn-1").await;
    let (entered_0, release_0) = fixture.arm_group_begun();
    let m0 = named(ItemFamily::AgentMessage, "msg-f1-barrier");
    let m1 = named(ItemFamily::AgentMessage, "msg-f1-succ");
    let task_0 = tokio::spawn(fixture.publisher.publish_commit(
        fixture.stamp(3),
        vec![drafted(&m0, reply("barrier"))],
        0,
    ));
    wait_gate(entered_0).await;

    let task_a = tokio::spawn(fixture.publisher.publish_commit(
        fixture.stamp(4),
        vec![finished("wrong-turn")],
        0,
    ));
    let task_b = tokio::spawn(fixture.publisher.publish_commit(
        fixture.stamp(5),
        vec![drafted(&m1, reply("survivor"))],
        0,
    ));
    release_0.send(()).expect("release barrier");
    assert_eq!(
        task_0.await.expect("barrier"),
        DurablePublicationOutcome::Shown
    );

    assert!(matches!(
        task_a.await.expect("failed predecessor"),
        DurablePublicationOutcome::NotShown
    ));
    assert_eq!(
        task_b.await.expect("successor"),
        DurablePublicationOutcome::NotShown,
        "skipped stamp 4 after failed predecessor must keep the successor unshown"
    );
    let InboxAppliedState::Live {
        last_applied_stamp,
        durable_coverage,
        ..
    } = fixture.inbox.applied_state(fixture.incarnation)
    else {
        panic!("expected live inbox");
    };
    assert_eq!(fixture.publisher.saves().status().lost, 1);
    assert_eq!(last_applied_stamp, Some(3));
    assert_eq!(durable_coverage, Some(3));
    assert!(fixture.writer.is_idle());
}

/// F2a: a coalesced invalid `TurnEnded` + new draft rolls back BOTH `log_record` and
/// `TypedItemView` (`current_turn == Some("turn-1")`), so replayed B gets `turn == Some("turn-1")`
/// and a subsequent `TurnEnded("turn-1", Lost)` cleanly interrupts B's item.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn f2_failed_invalid_turn_end_coalesced_with_draft_restores_turn_for_replay_and_loss() {
    let fixture = ClosureFixture::new(210).await;
    fixture.rebase_and_start("turn-1").await;
    let (entered_0, release_0) = fixture.arm_group_begun();
    let m0 = named(ItemFamily::AgentMessage, "msg-f2a-barrier");
    let m1 = named(ItemFamily::AgentMessage, "msg-f2a-new-draft");
    let task_0 = tokio::spawn(fixture.publisher.publish_commit(
        fixture.stamp(3),
        vec![drafted(&m0, reply("barrier")), completed(&m0)],
        0,
    ));
    wait_gate(entered_0).await;

    let task_a = tokio::spawn(fixture.publisher.publish_commit(
        fixture.stamp(4),
        vec![finished("wrong-turn")],
        0,
    ));
    let task_b = tokio::spawn(fixture.publisher.publish_commit(
        fixture.stamp(5),
        vec![drafted(&m1, reply("surviving-draft"))],
        0,
    ));
    release_0.send(()).expect("release barrier");
    assert_eq!(
        task_0.await.expect("barrier"),
        DurablePublicationOutcome::Shown
    );
    assert!(matches!(
        task_a.await.expect("task A"),
        DurablePublicationOutcome::NotShown
    ));
    assert_eq!(
        task_b.await.expect("task B"),
        DurablePublicationOutcome::NotShown
    );

    assert_eq!(fixture.publisher.saves().status().lost, 1);
    // Owner rebases after refusal while turn-1 is still active, then loses turn-1.
    assert_eq!(
        fixture
            .publisher
            .publish_rebase(fixture.stamp(6), running_baseline("turn-1"))
            .await,
        DurablePublicationOutcome::Shown
    );
    fixture.commit_applied(7, vec![ended("turn-1")]).await;

    let events = fixture.read_events().await;
    assert_eq!(
        saved_payload_kinds(&fixture.writer, &fixture.key).await,
        [
            "turnStarted",
            "itemFinished",
            "itemOpened",
            "itemInterrupted",
            "turnEnded",
        ]
    );
    let SessionLogEventPayload::ItemOpened { item: opened } = &events[2].record.payload else {
        panic!("expected replayed ItemOpened at index 2");
    };
    let SessionLogEventPayload::ItemInterrupted { item: interrupted } = &events[3].record.payload
    else {
        panic!("expected ItemInterrupted at index 3");
    };
    assert_eq!(opened.turn.as_ref().map(|t| t.as_str()), Some("turn-1"));
    assert_eq!(opened.id, interrupted.id);
    assert_eq!(opened.order, interrupted.order);
    assert!(matches!(
        &events[4].record.payload,
        SessionLogEventPayload::TurnEnded {
            outcome: TurnEndOutcome::Lost,
            ..
        }
    ));
    fixture.assert_idle_no_open_parts().await;
}

/// F2b: when a `Completed` commit fails (log refusal), `placed.completed` rolls back in
/// `TypedItemView` so retrying `Completed` emits `TypedItemChange::Completed` and persists
/// `ItemFinished` in SQLite.
#[tokio::test]
async fn f2_failed_completed_rolls_back_allocator_so_retry_persists_item_finished() {
    let fixture = ClosureFixture::new(220).await;
    fixture.rebase_and_start("turn-1").await;
    let msg = named(ItemFamily::AgentMessage, "msg-f2b");
    fixture
        .commit_applied(3, vec![drafted(&msg, reply("complete me"))])
        .await;

    let failed = fixture
        .publisher
        .publish_commit(
            fixture.stamp(4),
            vec![completed(&msg), finished("wrong-turn")],
            0,
        )
        .await;
    assert_eq!(failed, DurablePublicationOutcome::NotShown);
    assert_eq!(fixture.publisher.saves().status().lost, 1);

    // Retry `Completed` alone: `placed.completed` must have rolled back to false.
    fixture.commit_applied(4, vec![completed(&msg)]).await;
    assert_eq!(
        saved_payload_kinds(&fixture.writer, &fixture.key).await,
        ["turnStarted", "itemOpened", "itemFinished"]
    );
    fixture.assert_idle_no_open_parts().await;
}

/// F3: BOTH a named message AND a local-handle item opened during running turn `T` retain exact
/// fixed identity metadata (`id`, `order`, `group`, `first_seen_at_ms`, `turn`) across a
/// running-turn projection replacement and continuing drafts + completion.
#[tokio::test]
async fn f3_continuing_named_and_local_drafts_keep_fixed_identity_across_running_rebase() {
    let fixture = ClosureFixture::new(230).await;
    fixture.rebase_and_start("turn-1").await;
    let named_corr = named(ItemFamily::AgentMessage, "msg-f3-named");
    let local_corr = local(ItemFamily::AgentMessage, 42);
    fixture
        .commit_applied(
            3,
            vec![
                drafted(&named_corr, reply("named-1")),
                drafted(&local_corr, reply("local-1")),
            ],
        )
        .await;

    assert_eq!(
        fixture
            .publisher
            .publish_rebase(fixture.stamp(4), running_baseline("turn-1"))
            .await,
        DurablePublicationOutcome::Shown
    );

    // Continue drafting BOTH items under their same correlations, then finish both.
    fixture
        .commit_applied(
            5,
            vec![
                drafted(&named_corr, reply("named-1+2")),
                drafted(&local_corr, reply("local-1+2")),
                completed(&named_corr),
                completed(&local_corr),
            ],
        )
        .await;

    let events = fixture.read_events().await;
    assert_eq!(
        saved_payload_kinds(&fixture.writer, &fixture.key).await,
        [
            "turnStarted",
            "itemOpened",
            "itemOpened",
            "itemFinished",
            "itemFinished",
        ]
    );
    for (open_idx, fin_idx) in [(1, 3), (2, 4)] {
        let SessionLogEventPayload::ItemOpened { item: opened } = &events[open_idx].record.payload
        else {
            panic!("expected ItemOpened at {open_idx}");
        };
        let SessionLogEventPayload::ItemFinished { item: finished } =
            &events[fin_idx].record.payload
        else {
            panic!("expected ItemFinished at {fin_idx}");
        };
        assert_eq!(opened.id, finished.id);
        assert_eq!(opened.order, finished.order);
        assert_eq!(item_group(opened), item_group(finished));
        assert_eq!(opened.first_seen_at_ms, finished.first_seen_at_ms);
        assert_eq!(opened.turn, finished.turn);
        assert_eq!(opened.turn.as_ref().map(|t| t.as_str()), Some("turn-1"));
    }
    assert_eq!(assistant_texts(&fixture).await, ["named-1+2", "local-1+2"]);
    fixture.assert_idle_no_open_parts().await;
}

/// F4 and G1: aborting the only, leading, or trailing caller after planning leaves every save
/// and its place in the inbox intact.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn f4_caller_cancellation_after_planning_preserves_the_whole_run() {
    let fixture = ClosureFixture::new(240).await;
    fixture.rebase_and_start("turn-1").await;
    let message = named(ItemFamily::AgentMessage, "msg-f4-single");
    let (entered, release) = fixture.publisher.arm_after_plan_pause_for_test();
    let task = tokio::spawn(fixture.publisher.publish_commit(
        fixture.stamp(3),
        vec![drafted(&message, reply("single"))],
        0,
    ));
    wait_gate(entered).await;
    task.abort();
    assert!(task.await.expect_err("cancelled").is_cancelled());
    assert!(!fixture.writer.is_idle());
    assert_eq!(fixture.publisher.saves().status().unsaved, 1);
    release.send(()).expect("release submit");
    fixture.commit_applied(4, vec![completed(&message)]).await;
    assert_eq!(
        saved_payload_kinds(&fixture.writer, &fixture.key).await,
        ["turnStarted", "itemOpened", "itemFinished"]
    );
    assert_eq!(
        super::review_r3::saved_finished_texts(&fixture).await,
        ["single"]
    );
    assert_eq!(assistant_texts(&fixture).await, ["single"]);
    fixture.assert_idle_no_open_parts().await;

    for (seed, drop_first) in [(250, false), (260, true)] {
        let pair = ClosureFixture::new(seed).await;
        pair.rebase_and_start("turn-1").await;
        let (entered, release) = pair.arm_group_begun();
        let barrier_item = named(ItemFamily::AgentMessage, "msg-f4-m0");
        let barrier = tokio::spawn(pair.publisher.publish_commit(
            pair.stamp(3),
            vec![
                drafted(&barrier_item, reply("zero")),
                completed(&barrier_item),
            ],
            0,
        ));
        wait_gate(entered).await;
        let groups_before_pair = pair
            .group_begun_count
            .load(std::sync::atomic::Ordering::SeqCst);
        let [first, second] = [(4, "one"), (5, "two")].map(|(seq, body)| {
            let message = named(ItemFamily::AgentMessage, body);
            tokio::spawn(pair.publisher.publish_commit(
                pair.stamp(seq),
                vec![drafted(&message, reply(body)), completed(&message)],
                0,
            ))
        });
        let (entered_plan, release_plan) = pair.publisher.arm_after_plan_pause_for_test();
        release.send(()).expect("release barrier");
        wait_gate(entered_plan).await;
        let (cancelled, survivor) = if drop_first {
            (first, second)
        } else {
            (second, first)
        };
        cancelled.abort();
        assert!(cancelled.await.expect_err("cancelled").is_cancelled());
        assert_eq!(pair.publisher.saves().status().unsaved, 2);
        release_plan.send(()).expect("release submit");

        assert_eq!(
            barrier.await.expect("barrier"),
            DurablePublicationOutcome::Shown
        );
        assert_eq!(
            survivor.await.expect("survivor"),
            DurablePublicationOutcome::Shown
        );
        super::within_steps("both hub offers", async {
            while !matches!(
                pair.inbox.applied_state(pair.incarnation),
                InboxAppliedState::Live {
                    last_applied_stamp: Some(5),
                    durable_coverage: Some(4),
                    ..
                }
            ) {
                tokio::task::yield_now().await;
            }
        })
        .await;
        assert_eq!(
            pair.group_begun_count
                .load(std::sync::atomic::Ordering::SeqCst),
            groups_before_pair + 1,
            "both commits must still share one writer group"
        );
        let expected = ["zero", "one", "two"];
        assert_eq!(
            super::review_r3::saved_finished_texts(&pair).await,
            expected
        );
        assert_eq!(assistant_texts(&pair).await, expected);
        assert_eq!(pair.publisher.saves().status().lost, 0);
        assert_eq!(
            pair.publisher
                .publish_rebase(pair.stamp(6), running_baseline("turn-1"))
                .await,
            DurablePublicationOutcome::Shown
        );
        assert!(matches!(
            pair.inbox.applied_state(pair.incarnation),
            InboxAppliedState::Live {
                last_applied_stamp: Some(6),
                durable_coverage: Some(4),
                ..
            }
        ));
        pair.assert_idle_no_open_parts().await;
    }
}

/// F5: per-session `StageQueue` + incarnation fence serialize and isolate a superseded owner
/// (both held at registration lookup and in-flight with rollback) from a replacement owner.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn f5_superseded_owner_held_at_lookup_or_rollback_never_corrupts_replacement_owner() {
    // The queued end still closes turn-1. The replacement starts its own turn afterwards.
    let fx1 = ClosureFixture::new(270).await;
    fx1.rebase_and_start("turn-1").await;
    let held_lookup = fx1.scope_lookup.hold_lookup().await;
    let old_end = tokio::spawn(fx1.publisher.publish_commit(
        fx1.stamp(3),
        vec![ended("turn-1")],
        0,
    ));
    assert_eq!(
        saved_payload_kinds(&fx1.writer, &fx1.key).await,
        ["turnStarted"]
    );
    assert!(!old_end.is_finished());

    let new_inc = fixed_v7(279);
    fx1.inbox
        .install_incarnation(Some(fx1.incarnation), new_inc)
        .expect("replace incarnation");
    let new_pub = DurablePublisher::for_hub_session(&fx1.hub, &fx1.session, fx1.inbox.clone());
    assert_eq!(new_pub.saves().status().unsaved, 1);
    let new_stamp = |seq| HubPublicationStamp {
        incarnation: new_inc,
        sequence: seq,
    };
    let new_rebase = tokio::spawn(new_pub.publish_rebase(new_stamp(1), baseline()));
    let m_new = named(ItemFamily::AgentMessage, "msg-f5-new");
    let new_draft = tokio::spawn(new_pub.publish_commit(
        new_stamp(2),
        vec![started("turn-2"), drafted(&m_new, reply("replacement"))],
        0,
    ));
    drop(held_lookup);

    assert_eq!(
        old_end.await.expect("old end"),
        DurablePublicationOutcome::NotShown
    );
    assert_eq!(
        new_rebase.await.expect("new rebase"),
        DurablePublicationOutcome::Shown
    );
    assert_eq!(
        new_draft.await.expect("new draft"),
        DurablePublicationOutcome::Shown
    );
    let events1 = fx1.read_events().await;
    assert_eq!(
        events1
            .iter()
            .map(|event| event.record.payload.kind())
            .collect::<Vec<_>>(),
        ["turnStarted", "turnEnded", "turnStarted", "itemOpened"],
        "the old end must precede the replacement's turn"
    );
    let Some(SessionLogEventPayload::ItemOpened { item }) =
        events1.last().map(|ev| &ev.record.payload)
    else {
        panic!("expected replacement ItemOpened last");
    };
    assert_eq!(item.turn.as_ref().map(|t| t.as_str()), Some("turn-2"));
    assert_eq!(new_pub.saves().status().lost, 0);
    assert_eq!(assistant_texts(&fx1).await, ["replacement"]);
    assert!(fx1.writer.is_idle());

    // Sub-case 2: old owner has a coalesced invalid save in flight at `GroupBegun` that rolls back
    // while replacement installs on the SAME shared `StageQueue` and drafts under `turn-2`.
    let fx2 = ClosureFixture::new(280).await;
    fx2.rebase_and_start("turn-1").await;
    let (entered_0, release_0) = fx2.arm_group_begun();
    let m0 = named(ItemFamily::AgentMessage, "msg-f5-barrier");
    let old_m = named(ItemFamily::AgentMessage, "msg-f5-old-rolled");
    let new_m = named(ItemFamily::AgentMessage, "msg-f5-new-after-rollback");
    let task_0 = tokio::spawn(fx2.publisher.publish_commit(
        fx2.stamp(3),
        vec![drafted(&m0, reply("barrier")), completed(&m0)],
        0,
    ));
    wait_gate(entered_0).await;

    let old_bad = tokio::spawn(fx2.publisher.publish_commit(
        fx2.stamp(4),
        vec![finished("wrong-turn")],
        0,
    ));
    let old_sib = tokio::spawn(fx2.publisher.publish_commit(
        fx2.stamp(5),
        vec![drafted(&old_m, reply("old-sibling"))],
        0,
    ));
    let (entered_old, release_old) = fx2.arm_group_begun();
    release_0.send(()).expect("release barrier");
    assert_eq!(
        task_0.await.expect("barrier"),
        DurablePublicationOutcome::Shown
    );
    wait_gate(entered_old).await;

    let new_inc2 = fixed_v7(289);
    fx2.inbox
        .install_incarnation(Some(fx2.incarnation), new_inc2)
        .expect("replace incarnation 2");
    let new_pub2 = DurablePublisher::for_hub_session(&fx2.hub, &fx2.session, fx2.inbox.clone());
    let new_stamp2 = |seq| HubPublicationStamp {
        incarnation: new_inc2,
        sequence: seq,
    };
    let new_rebase2 =
        tokio::spawn(new_pub2.publish_rebase(new_stamp2(1), running_baseline("turn-2")));
    let new_draft2 = tokio::spawn(new_pub2.publish_commit(
        new_stamp2(2),
        vec![
            ended("turn-1"),
            started("turn-2"),
            drafted(&new_m, reply("clean-successor")),
        ],
        0,
    ));
    release_old.send(()).expect("release old coalesced save");

    assert_eq!(
        old_bad.await.expect("old bad"),
        DurablePublicationOutcome::NotShown
    );
    assert_eq!(
        old_sib.await.expect("old sib"),
        DurablePublicationOutcome::NotShown
    );
    assert_eq!(
        new_rebase2.await.expect("new rebase 2"),
        DurablePublicationOutcome::Shown
    );
    assert_eq!(
        new_draft2.await.expect("new draft 2"),
        DurablePublicationOutcome::Shown
    );
    let events2 = fx2.read_events().await;
    assert_eq!(
        events2
            .iter()
            .map(|event| event.record.payload.kind())
            .collect::<Vec<_>>(),
        [
            "turnStarted",
            "itemFinished",
            "itemOpened",
            "itemInterrupted",
            "turnEnded",
            "turnStarted",
            "itemOpened"
        ],
        "the sibling stays on turn-1 and closes before turn-2"
    );
    let SessionLogEventPayload::ItemOpened { item: old } = &events2[2].record.payload else {
        panic!("missing old sibling");
    };
    let SessionLogEventPayload::ItemInterrupted { item: interrupted } = &events2[3].record.payload
    else {
        panic!("missing old sibling interruption");
    };
    assert_eq!(old.turn.as_ref().map(|t| t.as_str()), Some("turn-1"));
    assert_eq!(old.id, interrupted.id);
    assert!(matches!(&interrupted.body, ItemBody::Assistant {
        body: AssistantBody::Message { text }, ..
    } if text.text() == "old-sibling"));
    assert_eq!(
        new_pub2.saves().status().lost,
        1,
        "only the invalid end was lost"
    );
    let Some(SessionLogEventPayload::ItemOpened { item: succ }) =
        events2.last().map(|ev| &ev.record.payload)
    else {
        panic!("expected successor ItemOpened last");
    };
    assert_eq!(succ.turn.as_ref().map(|t| t.as_str()), Some("turn-2"));
    assert_eq!(assistant_texts(&fx2).await, ["clean-successor"]);
    assert!(fx2.writer.is_idle());
}

#[tokio::test]
async fn queued_saves_survive_replacement_before_staging() {
    let fixture = ClosureFixture::new(290).await;
    fixture.rebase_and_start("turn-1").await;
    let first = named(ItemFamily::AgentMessage, "first");
    let second = named(ItemFamily::AgentMessage, "second");
    // Enqueue both on this single-threaded runtime before the driver gets another turn.
    let first_save = fixture.publisher.publish_commit(
        fixture.stamp(3),
        vec![drafted(&first, reply("one")), completed(&first)],
        0,
    );
    let second_save = fixture.publisher.publish_commit(
        fixture.stamp(4),
        vec![
            drafted(&second, reply("two")),
            completed(&second),
            ended("turn-1"),
        ],
        0,
    );
    let incarnation = fixed_v7(299);
    fixture
        .inbox
        .install_incarnation(Some(fixture.incarnation), incarnation)
        .expect("replace before staging");
    let replacement =
        DurablePublisher::for_hub_session(&fixture.hub, &fixture.session, fixture.inbox.clone());
    assert_eq!(replacement.saves().status().unsaved, 2);
    let rebase = replacement.publish_rebase(
        HubPublicationStamp {
            incarnation,
            sequence: 1,
        },
        baseline(),
    );

    let (first_result, second_result, rebased) = super::within_steps("replacement rebase", async {
        tokio::join!(first_save, second_save, rebase)
    })
    .await;
    assert_eq!(
        super::review_r3::saved_finished_texts(&fixture).await,
        ["one", "two"]
    );
    assert_eq!(
        saved_payload_kinds(&fixture.writer, &fixture.key).await,
        ["turnStarted", "itemFinished", "itemFinished", "turnEnded"]
    );
    assert_eq!(first_result, DurablePublicationOutcome::NotShown);
    assert_eq!(second_result, DurablePublicationOutcome::NotShown);
    let settled = replacement.saves().status();
    assert_eq!((settled.unsaved, settled.lost), (0, 0));
    assert_eq!(rebased, DurablePublicationOutcome::Shown);
    assert!(matches!(
        fixture.inbox.applied_state(incarnation),
        InboxAppliedState::Live {
            last_applied_stamp: Some(1),
            durable_coverage: Some(4),
            ..
        }
    ));
    fixture.assert_idle_no_open_parts().await;
}

#[tokio::test]
async fn queued_saves_survive_dropping_an_unpolled_caller() {
    let fixture = ClosureFixture::new(300).await;
    fixture.rebase_and_start("turn-1").await;
    let message = named(ItemFamily::AgentMessage, "orphan");
    let receipt = fixture.publisher.publish_commit(
        fixture.stamp(3),
        vec![drafted(&message, reply("keep me")), completed(&message)],
        0,
    );
    drop(receipt);
    let following = super::within_steps(
        "turn end after dropped caller",
        fixture
            .publisher
            .publish_commit(fixture.stamp(4), vec![ended("turn-1")], 0),
    )
    .await;

    assert_eq!(
        super::review_r3::saved_finished_texts(&fixture).await,
        ["keep me"]
    );
    assert_eq!(
        saved_payload_kinds(&fixture.writer, &fixture.key).await,
        ["turnStarted", "itemFinished", "turnEnded"]
    );
    assert_eq!(following, DurablePublicationOutcome::Shown);
    fixture.assert_idle_no_open_parts().await;
}
