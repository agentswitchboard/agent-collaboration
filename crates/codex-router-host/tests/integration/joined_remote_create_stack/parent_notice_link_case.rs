//! `approvals/DEL-15` V14 (R51, R52) on Mac A's real shared link: real Tokio Central offers
//! notices over the one machine socket, through Mac A's real link driver, `MacCallTable`, demux,
//! notice lane and writer, to a hold in front of the real Host port. Eight stalled notices
//! fill the notice cap; the ninth is refused at physical admission without closing the link
//! and never reaches the Host; Central's `CreateSession` for this Mac still completes over the
//! same socket while the eight wait; and once released the eight settle and the link serves the
//! parent's next call. Every wait is on a count, never on time.

use central_link_protocol::session_create_rpc::CreateRemoteSessionReply;
use serde_json::json;

use super::fixture::TwoMacRemoteCreateStack;
use super::parent_approval_support::{ChildHolder, coordination, notices_answered, parent_proof};

const PARENT_OPERATION: &str = "019a0000-0000-7000-8000-00000000d181";
const CREATE_OPERATION: &str = "019a0000-0000-7000-8000-00000000d182";
const OWNER_HUMAN_ID: &str = "mac-a-real-owner";
/// The oracle's own notice cap (`approvals/R51`), not the production constant.
const NOTICE_CAP: u16 = 8;

#[tokio::test]
async fn eight_stalled_notices_refuse_the_ninth_and_leave_the_shared_link_serving_creates() {
    // Arrange: a live parent on Mac A, its delegate child, and a closed hold at the Host port.
    let stack = TwoMacRemoteCreateStack::start().await;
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
    // Mac A executes an owner's create only once it knows its owner, as Mac B does.
    stack.mac_a.supervisor.set_owner_human_id_for_test(
        message_board::HumanId::try_from(OWNER_HUMAN_ID.to_owned()).unwrap(),
    );
    let hold = &stack.mac_a.notice_hold;
    hold.close();

    // Act: eight notices reach the Host port and stall there.
    for ordinal in 1..=NOTICE_CAP {
        holder.raise(&child, ordinal).await;
        hold.until_arrived(usize::from(ordinal)).await;
    }
    // The ninth is answered by the link itself.
    holder.raise(&child, NOTICE_CAP + 1).await;
    notices_answered(&stack, 1).await;

    // Assert (R51): only the ninth was answered, and it never reached the Host.
    assert_eq!(hold.arrived(), usize::from(NOTICE_CAP));

    // Act / Assert (R51): another call kind still completes on the same socket meanwhile.
    let created = stack
        .owner_create(TwoMacRemoteCreateStack::owner_request(
            CREATE_OPERATION,
            stack.mac_a.machine_id.clone(),
            Some(stack.workspace_a.clone()),
            stack.mac_a.root.path(),
            "acceptEdits",
            false,
        ))
        .await;
    let CreateRemoteSessionReply::Created { target, .. } = created else {
        panic!("Mac A's create did not complete while notices stalled: {created:?}");
    };
    assert_eq!(target.machine_id, stack.mac_a.machine_id);
    assert_eq!(hold.arrived(), usize::from(NOTICE_CAP));

    // Act: the stalled notices are let through.
    hold.release();

    // Assert: all eight settle on the live link, and it serves the parent's next call.
    notices_answered(&stack, u64::from(NOTICE_CAP) + 1).await;
    let page = coordination(&stack, Some(&bearer), "approval_list", json!({})).await;
    assert_eq!(
        page.returned()["items"].as_array().unwrap().len(),
        usize::from(NOTICE_CAP) + 1
    );

    drop(holder);
    stack.close().await;
}
