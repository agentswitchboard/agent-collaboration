//! `approvals/DEL-15` V15 (R52, R53) through the real path: Central's id-only notices reach a
//! live parent on Mac A through its real link, notice lane and `ExternalProviderSupervisor`.
//! A busy parent keeps its notices and gets one batched prompt at its next idle boundary
//! (the first 64, saying more arrived, each id once however often it was offered) and no
//! second wake, while `approval_list` pages all 105; a notice for a parent this Mac does not
//! hold, or whose run is closed, is `NotHere` and prompts nothing; after the link reconnects,
//! Central offers again only what the parent has not read. Each notice is awaited on
//! Central's own count of answered notice offers, never on time.
#![expect(
    clippy::unwrap_used,
    reason = "Joined E2E cases fail at the unexpected boundary."
)]

use std::collections::BTreeSet;

use collaboration_contracts::ProviderConversationBackend as _;
use collaboration_protocol::{
    ConversationCloseRequest, ConversationOperationWaitRequest, OperationId, PositiveSeconds,
    ProviderIdentity, SessionId, SessionRef,
};
use serde_json::{Value, json};
use switchboard_message_system::approval_notice_driver::ApprovalNoticeDelivery;
use workspace_ids::ApprovalRequestId;

use super::fixture::TwoMacRemoteCreateStack;
use super::parent_approval_probes::redial_mac_a;
use super::parent_approval_support::{
    ChildHolder, central_rows, coordination, notices_answered, parent_proof, text,
};

const PARENT_OPERATION: &str = "019a0000-0000-7000-8000-00000000d161";
const CLOSE_OPERATION: &str = "019a0000-0000-7000-8000-00000000d162";
const UNKNOWN_PARENT: &str = "019a0000-0000-7000-8000-00000000d163";
const NOTICED_REQUEST: &str = "019a0000-0000-7000-8000-00000000d164";
const MORE_ARRIVED: &str = "More arrived than are listed here.";
const PAGE_HINT: &str = "following Page.next until it is null";

/// Every request the parent can page through, following `next` until it is null.
async fn list_all(stack: &TwoMacRemoteCreateStack, bearer: &str) -> Vec<String> {
    let mut listed = Vec::new();
    let mut cursor = Value::Null;
    loop {
        let arguments = if cursor.is_null() {
            json!({})
        } else {
            json!({"cursor": cursor})
        };
        let page = coordination(stack, Some(bearer), "approval_list", arguments).await;
        let page = page.returned();
        for item in page["items"].as_array().unwrap() {
            listed.push(item["requestId"].as_str().unwrap().to_owned());
        }
        cursor = page["next"].clone();
        if cursor.is_null() {
            return listed;
        }
    }
}

#[tokio::test]
async fn a_busy_parent_drains_one_batch_of_the_first_64_and_pages_all_105() {
    // Arrange: a live parent and its delegate child.
    let stack = TwoMacRemoteCreateStack::start().await;
    let tap = stack.mac_a.prompt_tap();
    let (parent, _, bearer) = stack
        .mac_a
        .start_operator_session(
            PARENT_OPERATION,
            stack.workspace_a.clone(),
            stack.mac_a.root.path(),
        )
        .await;
    let proof = parent_proof(&stack, &parent).await;
    let mut holder = ChildHolder::open(&stack).await;
    let child = holder.delegate_of(&stack, &proof.central_session_id).await;

    // Act: the first notice starts a turn the case keeps open, so the parent is busy for the
    // other 104, each answered by the Mac before the next is raised.
    let mut requests: Vec<ApprovalRequestId> = vec![holder.raise(&child, 1).await];
    let first_turn = tap.next().await;
    assert!(first_turn.text.contains(requests[0].as_str()));
    notices_answered(&stack, 1).await;
    for ordinal in 2..=105_u16 {
        requests.push(holder.raise(&child, ordinal).await);
        notices_answered(&stack, u64::from(ordinal)).await;
    }
    // The same notices offered again to the same port while the parent is still busy.
    for duplicate in &requests[1..=2] {
        let answer = stack
            .mac_a
            .notice_port
            .deliver_notice(proof.central_session_id.clone(), duplicate.clone())
            .await;
        assert_eq!(answer, ApprovalNoticeDelivery::Kept);
    }
    first_turn.release().await;
    let batch = tap.next().await;

    // Assert (R53): one batched prompt at the idle boundary, naming the first 64 queued ids
    // in arrival order and no later one, saying more arrived and how to page them all.
    assert_eq!(batch.session_id, String::from(parent.session_id.clone()));
    let queued = &requests[1..];
    let positions: Vec<usize> = queued[..64]
        .iter()
        .map(|request| {
            batch
                .text
                .find(request.as_str())
                .unwrap_or_else(|| panic!("{request} missing: {}", batch.text))
        })
        .collect();
    assert!(
        positions.windows(2).all(|pair| pair[0] < pair[1]),
        "the batch lists its ids out of arrival order: {}",
        batch.text
    );
    for request in &queued[64..] {
        assert!(!batch.text.contains(request.as_str()), "{request}");
    }
    assert!(batch.text.contains(MORE_ARRIVED), "{}", batch.text);
    assert!(batch.text.contains(PAGE_HINT), "{}", batch.text);
    for duplicate in &requests[1..=2] {
        assert_eq!(
            batch.text.matches(duplicate.as_str()).count(),
            1,
            "{duplicate}"
        );
    }
    batch.release().await;

    // Assert: one batch drained the queue; no second wake follows it.
    assert!(
        tap.none_waiting().await,
        "a second prompt followed the batch"
    );

    // Assert (R50): paging from the start reaches every one of the 105, once each.
    let listed = list_all(&stack, &bearer).await;
    assert_eq!(listed.len(), 105, "{listed:?}");
    let expected: BTreeSet<_> = requests.iter().map(|id| id.as_str().to_owned()).collect();
    assert_eq!(listed.into_iter().collect::<BTreeSet<_>>(), expected);

    drop(holder);
    stack.close().await;
}

#[tokio::test]
async fn a_duplicate_offered_while_the_batched_prompt_is_in_flight_wakes_the_parent_once() {
    // Arrange: a live parent, busy on its first notice's turn, keeps a second notice.
    let stack = TwoMacRemoteCreateStack::start().await;
    let tap = stack.mac_a.prompt_tap();
    let (parent, _, _) = stack
        .mac_a
        .start_operator_session(
            PARENT_OPERATION,
            stack.workspace_a.clone(),
            stack.mac_a.root.path(),
        )
        .await;
    let proof = parent_proof(&stack, &parent).await;
    let mut holder = ChildHolder::open(&stack).await;
    let child = holder.delegate_of(&stack, &proof.central_session_id).await;
    let first = holder.raise(&child, 1).await;
    let first_turn = tap.next().await;
    assert!(first_turn.text.contains(first.as_str()));
    notices_answered(&stack, 1).await;
    let kept = holder.raise(&child, 2).await;
    notices_answered(&stack, 2).await;

    // Act: at the idle boundary the watcher takes the kept notice as one batch and is held
    // before it submits.
    let pauses = &stack.mac_a.notice_pauses;
    pauses.before_drain_submits.hold_next();
    first_turn.release().await;
    assert_eq!(
        pauses.before_drain_submits.until_held().await,
        vec![kept.clone()]
    );
    // The first turn's send can still hold the binding after the run looks idle; a batch
    // submitted under that hold is handed back busy, and its retry would wait behind the
    // settlement held below.
    stack
        .mac_a
        .supervisor
        .wait_until_no_send_holds(&parent)
        .await;
    // The batched prompt's settlement waits until the case lets it go: until then the batch
    // is out and its submission in flight.
    let settling = &pauses.before_drain_settles;
    settling.hold_next();
    pauses.before_drain_submits.release();
    let batch = tap.next().await;
    assert!(batch.text.contains(kept.as_str()), "{}", batch.text);
    // Central offers the kept notice again while its batch is in flight.
    let mut again = stack
        .mac_a
        .notice_port
        .deliver_notice(proof.central_session_id.clone(), kept.clone());
    tokio::select! {
        biased;
        answer = &mut again => panic!("duplicate answered before batch settlement: {answer:?}"),
        () = std::future::ready(()) => {}
    }
    batch.release().await;
    assert_eq!(settling.until_held().await, vec![kept.clone()]);
    settling.release();
    assert_eq!(again.await, ApprovalNoticeDelivery::Received);

    // Assert: the run's next prompt is a later notice's own, never a second wake for the
    // duplicate, and nothing follows it.
    let later = holder.raise(&child, 3).await;
    let next = tap.next().await;
    assert!(next.text.contains(later.as_str()), "{}", next.text);
    assert!(!next.text.contains(kept.as_str()), "{}", next.text);
    next.release().await;
    assert!(tap.none_waiting().await, "a second prompt followed");
    let batches_naming_kept = settling
        .arrivals()
        .iter()
        .filter(|batch| batch.contains(&kept))
        .count();
    assert_eq!(batches_naming_kept, 1, "{:?}", settling.arrivals());

    drop(holder);
    stack.close().await;
}

#[tokio::test]
async fn a_notice_for_an_unknown_or_closed_parent_is_not_here_and_prompts_nothing() {
    // Arrange: a live parent on Mac A, listened to at the prompt tap.
    let stack = TwoMacRemoteCreateStack::start().await;
    let tap = stack.mac_a.prompt_tap();
    let (parent, parent_central, _) = stack
        .mac_a
        .start_operator_session(
            PARENT_OPERATION,
            stack.workspace_a.clone(),
            stack.mac_a.root.path(),
        )
        .await;
    let port = &stack.mac_a.notice_port;
    let request: ApprovalRequestId = NOTICED_REQUEST.parse().unwrap();

    // Act / Assert (R52): a Central session this Mac holds no credential for is not here.
    let unknown = port
        .deliver_notice(UNKNOWN_PARENT.parse().unwrap(), request.clone())
        .await;
    assert_eq!(unknown, ApprovalNoticeDelivery::NotHere);

    // Act: the parent's run is closed.
    let caller = ProviderIdentity::Session(SessionRef {
        endpoint: stack.mac_a.endpoint.clone(),
        session_id: SessionId::try_from("owner-bootstrap".to_owned()).unwrap(),
    });
    let close = OperationId::try_from(CLOSE_OPERATION.to_owned()).unwrap();
    stack
        .mac_a
        .supervisor
        .close(ConversationCloseRequest {
            operation_id: close.clone(),
            target: parent,
            generation: None,
            requested_by: caller.clone(),
            approver: caller,
        })
        .await
        .unwrap();
    stack
        .mac_a
        .supervisor
        .wait(ConversationOperationWaitRequest {
            operation_id: close,
            timeout_seconds: PositiveSeconds::try_from(15).unwrap(),
        })
        .await
        .unwrap();

    // Assert: its own Central session is not here either, and no provider was prompted.
    let closed = port.deliver_notice(parent_central, request).await;
    assert_eq!(closed, ApprovalNoticeDelivery::NotHere);
    assert!(
        tap.none_waiting().await,
        "a closed or unknown parent was prompted"
    );

    stack.close().await;
}

#[tokio::test]
async fn after_the_link_reconnects_central_offers_again_only_what_the_parent_has_not_read() {
    // Arrange: two delivered notices; the parent reads the first.
    let stack = TwoMacRemoteCreateStack::start().await;
    let tap = stack.mac_a.prompt_tap();
    let (parent, parent_central, bearer) = stack
        .mac_a
        .start_operator_session(
            PARENT_OPERATION,
            stack.workspace_a.clone(),
            stack.mac_a.root.path(),
        )
        .await;
    let proof = parent_proof(&stack, &parent).await;
    let mut holder = ChildHolder::open(&stack).await;
    let child = holder.delegate_of(&stack, &proof.central_session_id).await;
    let read = holder.raise(&child, 1).await;
    tap.next().await.release().await;
    let unread = holder.raise(&child, 2).await;
    tap.next().await.release().await;
    let viewed = coordination(
        &stack,
        Some(&bearer),
        "approval_read",
        json!({"requestId": read}),
    )
    .await;
    assert_eq!(viewed.returned()["kind"], "request");
    let first_reads = central_rows(
        &stack,
        "SELECT request_id, CASE WHEN first_read_at IS NULL THEN 'unread' ELSE 'read' END \
         FROM approval_request_destinations WHERE session_id=? ORDER BY request_id",
        &[parent_central.as_str()],
    )
    .await;
    assert_eq!(
        first_reads,
        vec![
            vec![text(read.as_str()), text("read")],
            vec![text(unread.as_str()), text("unread")],
        ]
    );

    // Act: once Central holds both notices' answers (none dies with the retired socket and is
    // offered again), Mac A's physical link is retired and dials again, as after a network
    // loss.
    notices_answered(&stack, 2).await;
    redial_mac_a(&stack).await;
    // Central's recovery on the new connection offered the parent's unread notice, and the
    // Mac answered it.
    notices_answered(&stack, 3).await;

    // Central re-offers unread debt. This Router already handed it to the parent.
    assert!(
        tap.none_waiting().await,
        "reconnect duplicated an accepted prompt"
    );
    assert_eq!(
        stack
            .mac_a
            .notice_port
            .deliver_notice(parent_central, unread)
            .await,
        ApprovalNoticeDelivery::Received
    );
    assert!(tap.none_waiting().await);

    drop(holder);
    stack.close().await;
}
