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

/// F1 (negative control): when a predecessor genuinely fails (`LogRefused`), the successor at the
/// skipped stamp must NOT be falsely reported `Applied` (inbox preserves out-of-sequence refusal).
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
        DurablePublicationOutcome::Applied
    );

    assert!(matches!(
        task_a.await.expect("failed predecessor"),
        DurablePublicationOutcome::LogRefused(_)
    ));
    assert_eq!(
        task_b.await.expect("successor"),
        DurablePublicationOutcome::Refused,
        "skipped stamp 4 after failed predecessor must keep successor Refused"
    );
    let InboxAppliedState::Live {
        last_applied_stamp,
        durable_coverage,
        ..
    } = fixture.inbox.applied_state(fixture.incarnation)
    else {
        panic!("expected live inbox");
    };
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
        DurablePublicationOutcome::Applied
    );
    assert!(matches!(
        task_a.await.expect("task A"),
        DurablePublicationOutcome::LogRefused(_)
    ));
    assert_eq!(
        task_b.await.expect("task B"),
        DurablePublicationOutcome::Refused
    );

    // Owner rebases after refusal while turn-1 is still active, then loses turn-1.
    assert_eq!(
        fixture
            .publisher
            .publish_rebase(fixture.stamp(6), running_baseline("turn-1"))
            .await,
        DurablePublicationOutcome::Applied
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

/// F2b: when a `Completed` commit fails (`LogRefused`), `placed.completed` rolls back in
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
    assert!(matches!(failed, DurablePublicationOutcome::LogRefused(_)));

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
        DurablePublicationOutcome::Applied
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

/// F4: cancellation after planning and before the atomic submit cutoff drops `PendingSaveWork`
/// immediately, persists 0 rows for the cancelled commit, and re-stages surviving coalesced
/// commits cleanly.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn f4_cancellation_after_planning_before_submit_persists_zero_rows_and_retries_survivors() {
    // Part 1: single commit cancelled after planning -> immediate idle, 0 persisted rows.
    let p1 = ClosureFixture::new(240).await;
    p1.rebase_and_start("turn-1").await;
    let m_cancel = named(ItemFamily::AgentMessage, "msg-f4-single");
    let (entered, release) = p1.publisher.arm_after_plan_pause_for_test();
    let task = tokio::spawn(p1.publisher.publish_commit(
        p1.stamp(3),
        vec![drafted(&m_cancel, reply("never-saved"))],
        0,
    ));
    wait_gate(entered).await;

    task.abort();
    assert!(task.await.expect_err("cancelled").is_cancelled());
    assert!(
        p1.writer.is_idle(),
        "pre-submit cancel must drop PendingSaveWork synchronously before submit"
    );
    release.send(()).expect("release cutoff");
    for _ in 0..32 {
        tokio::task::yield_now().await;
    }
    assert_eq!(
        saved_payload_kinds(&p1.writer, &p1.key).await,
        ["turnStarted"]
    );
    assert!(assistant_texts(&p1).await.is_empty());
    assert!(p1.writer.is_idle());

    // Part 2: trailing cancel `[C1(4), C2(5)]` -> C2 cancels after planning -> C1 returns Applied
    // at stamp 4; SQLite and typed view contain ONLY C1's body (zero rows for C2).
    let p2 = ClosureFixture::new(250).await;
    p2.rebase_and_start("turn-1").await;
    let (entered_0, release_0) = p2.arm_group_begun();
    let m0 = named(ItemFamily::AgentMessage, "msg-f4-m0");
    let m1 = named(ItemFamily::AgentMessage, "msg-f4-m1");
    let m2 = named(ItemFamily::AgentMessage, "msg-f4-m2");
    let task_0 = tokio::spawn(p2.publisher.publish_commit(
        p2.stamp(3),
        vec![drafted(&m0, reply("zero")), completed(&m0)],
        0,
    ));
    wait_gate(entered_0).await;
    let task_c1 = tokio::spawn(p2.publisher.publish_commit(
        p2.stamp(4),
        vec![drafted(&m1, reply("one")), completed(&m1)],
        0,
    ));
    let task_c2 = tokio::spawn(p2.publisher.publish_commit(
        p2.stamp(5),
        vec![drafted(&m2, reply("two-cancelled")), completed(&m2)],
        0,
    ));
    let (entered_plan, release_plan) = p2.publisher.arm_after_plan_pause_for_test();
    release_0.send(()).expect("release barrier");
    wait_gate(entered_plan).await;
    task_c2.abort();
    assert!(task_c2.await.expect_err("C2 cancelled").is_cancelled());
    release_plan.send(()).expect("release cutoff");
    assert_eq!(
        task_0.await.expect("barrier"),
        DurablePublicationOutcome::Applied
    );
    assert_eq!(
        task_c1.await.expect("C1"),
        DurablePublicationOutcome::Applied
    );
    assert_eq!(
        super::review_r3::saved_finished_texts(&p2).await,
        ["zero", "one"]
    );
    assert_eq!(assistant_texts(&p2).await, ["zero", "one"]);
    assert!(matches!(
        p2.inbox.applied_state(p2.incarnation),
        InboxAppliedState::Live {
            last_applied_stamp: Some(4),
            ..
        }
    ));
    assert!(p2.writer.is_idle());

    // Part 3 (G1): leading cancel `[C1(4), C2(5)]` -> C1 cancels after planning (0 rows for C1);
    // C2 re-stages, saves to SQLite, and returns `Refused` (stamp 4 missing), repairing durable
    // coverage without prematurely installing stamp 5; subsequent rebase advances cleanly.
    let p3 = ClosureFixture::new(260).await;
    p3.rebase_and_start("turn-1").await;
    let (entered_0, release_0) = p3.arm_group_begun();
    let task_0 = tokio::spawn(p3.publisher.publish_commit(
        p3.stamp(3),
        vec![drafted(&m0, reply("zero")), completed(&m0)],
        0,
    ));
    wait_gate(entered_0).await;
    let task_c1 = tokio::spawn(p3.publisher.publish_commit(
        p3.stamp(4),
        vec![drafted(&m1, reply("one-cancelled")), completed(&m1)],
        0,
    ));
    let task_c2 = tokio::spawn(p3.publisher.publish_commit(
        p3.stamp(5),
        vec![drafted(&m2, reply("two-survives")), completed(&m2)],
        0,
    ));
    let (entered_plan, release_plan) = p3.publisher.arm_after_plan_pause_for_test();
    release_0.send(()).expect("release barrier");
    wait_gate(entered_plan).await;
    task_c1.abort();
    assert!(task_c1.await.expect_err("C1 cancelled").is_cancelled());
    release_plan.send(()).expect("release cutoff");
    assert_eq!(
        task_0.await.expect("barrier"),
        DurablePublicationOutcome::Applied
    );
    let outcome_c2 = task_c2.await.expect("C2 finishes");
    assert_eq!(outcome_c2, DurablePublicationOutcome::Refused);
    assert_eq!(
        super::review_r3::saved_finished_texts(&p3).await,
        ["zero", "two-survives"]
    );
    assert_eq!(assistant_texts(&p3).await, ["zero"]);
    assert!(matches!(
        p3.inbox.applied_state(p3.incarnation),
        InboxAppliedState::Live {
            last_applied_stamp: Some(3),
            durable_coverage: Some(3),
            ..
        }
    ));
    assert_eq!(
        p3.publisher
            .publish_rebase(p3.stamp(6), running_baseline("turn-1"))
            .await,
        DurablePublicationOutcome::Applied
    );
    assert!(matches!(
        p3.inbox.applied_state(p3.incarnation),
        InboxAppliedState::Live {
            last_applied_stamp: Some(6),
            durable_coverage: Some(3),
            ..
        }
    ));
    assert!(p3.writer.is_idle());
}

/// F5: per-session `StageQueue` + incarnation fence serialize and isolate a superseded owner
/// (both held at registration lookup and in-flight with rollback) from a replacement owner.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn f5_superseded_owner_held_at_lookup_or_rollback_never_corrupts_replacement_owner() {
    // Sub-case 1: old owner's `TurnEnded("turn-1")` held in `resolve_registration` while
    // replacement takes over the running `turn-1` and drafts a new item without restarting the
    // turn. If the old `TurnEnded` were not fenced, it would clear `current_turn` to `None`.
    let fx1 = ClosureFixture::new(270).await;
    fx1.rebase_and_start("turn-1").await;
    let held_lookup = fx1.scope_lookup.hold_lookup().await;
    let old_end = tokio::spawn(fx1.publisher.publish_commit(
        fx1.stamp(3),
        vec![ended("turn-1")],
        0,
    ));
    for _ in 0..16 {
        tokio::task::yield_now().await;
    }

    let new_inc = fixed_v7(279);
    fx1.inbox
        .install_incarnation(Some(fx1.incarnation), new_inc)
        .expect("replace incarnation");
    let new_pub = DurablePublisher::for_hub_session(&fx1.hub, &fx1.session, fx1.inbox.clone());
    let new_stamp = |seq| HubPublicationStamp {
        incarnation: new_inc,
        sequence: seq,
    };
    let new_rebase = tokio::spawn(new_pub.publish_rebase(new_stamp(1), running_baseline("turn-1")));
    let m_new = named(ItemFamily::AgentMessage, "msg-f5-new");
    let new_draft = tokio::spawn(new_pub.publish_commit(
        new_stamp(2),
        vec![drafted(&m_new, reply("replacement"))],
        0,
    ));
    drop(held_lookup);

    assert_eq!(
        old_end.await.expect("old end"),
        DurablePublicationOutcome::NotSaved
    );
    assert_eq!(
        new_rebase.await.expect("new rebase"),
        DurablePublicationOutcome::Applied
    );
    assert_eq!(
        new_draft.await.expect("new draft"),
        DurablePublicationOutcome::Applied
    );
    let events1 = fx1.read_events().await;
    assert_eq!(
        events1
            .iter()
            .map(|event| event.record.payload.kind())
            .collect::<Vec<_>>(),
        ["turnStarted", "itemOpened"],
        "the superseded turn end never reached SQLite"
    );
    let Some(SessionLogEventPayload::ItemOpened { item }) =
        events1.last().map(|ev| &ev.record.payload)
    else {
        panic!("expected replacement ItemOpened last");
    };
    assert_eq!(item.turn.as_ref().map(|t| t.as_str()), Some("turn-1"));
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
        DurablePublicationOutcome::Applied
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
        DurablePublicationOutcome::NotSaved
    );
    assert_eq!(
        old_sib.await.expect("old sib"),
        DurablePublicationOutcome::NotSaved
    );
    assert_eq!(
        new_rebase2.await.expect("new rebase 2"),
        DurablePublicationOutcome::Applied
    );
    assert_eq!(
        new_draft2.await.expect("new draft 2"),
        DurablePublicationOutcome::Applied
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
            "turnEnded",
            "turnStarted",
            "itemOpened"
        ],
        "SQLite retained neither the rolled-back turn end nor its sibling draft"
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
