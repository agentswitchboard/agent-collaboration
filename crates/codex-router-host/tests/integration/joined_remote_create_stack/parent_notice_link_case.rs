//! `approvals/DEL-15` V14 (R51, R52) on Mac A's real shared link: real Tokio Central offers
//! notices over the one machine socket, through Mac A's real link driver, `MacCallTable`, demux,
//! notice lane and writer, to a hold in front of the real Host port. Eight stalled notices
//! fill the notice cap. The ninth waits upstream while a create completes.
//! All nine settle on that socket and the parent can still list the requests.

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
async fn eight_stalled_notices_queue_the_ninth_and_leave_the_shared_link_serving_creates() {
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
    // Wait until Central has scheduled the ninth offer, with every slot still held.
    let queued = holder.raise(&child, NOTICE_CAP + 1).await;
    let runtime = stack
        .central
        .host
        .central(&stack.central.organization_id)
        .await
        .unwrap();
    runtime
        .runtime()
        .pause_points()
        .until_central_count(fleet_runtime::PausePoint::BeforeMacNoticeOffer, 9)
        .await;

    // Nothing reached a ninth Host slot.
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

    hold.release_one();
    hold.until_arrived(usize::from(NOTICE_CAP) + 1).await;
    assert_eq!(hold.host_asked().last().unwrap().as_str(), queued.as_str());
    hold.release();

    // Assert: all nine settle on the live link, and it serves the parent's next call.
    notices_answered(&stack, u64::from(NOTICE_CAP) + 1).await;
    let page = coordination(&stack, Some(&bearer), "approval_list", json!({})).await;
    assert_eq!(
        page.returned()["items"].as_array().unwrap().len(),
        usize::from(NOTICE_CAP) + 1
    );

    drop(holder);
    stack.close().await;
}
