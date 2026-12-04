//! A retired run's late ending answer reaches the store and is stopped by the
//! run fence, before the request is read or anything is written.
use approval_request_protocol::{DeliverEndingReply, RaiseReply, RegisterRunReply};
use fleet_approvals::{
    ApprovalDecisionReply, ApprovalHolderAdmission, ApprovalHolderScope, ApprovalRun,
};

use super::{
    approval_store_cases::{decide_input, fixture_with_owner, raise_and_commit, snapshot},
    fixtures::{key, person, provider, router_run},
};

#[tokio::test]
async fn a_retired_runs_late_received_is_refused_by_the_run_fence_and_writes_nothing() {
    // Arrange: run 1 is offered the ending of a decided approval.
    let (fixture, first_run, requester) = fixture_with_owner().await;
    let request = provider(&key(&first_run.run, 1), &requester, "Retired run fence");
    let (raised, _) = raise_and_commit(&fixture, &first_run, &request).await;
    assert!(matches!(raised, RaiseReply::Receipt { .. }));
    fixture.clock.set_millis(1);
    let (decided, _) = fixture
        .apply(None, async |store| {
            store
                .fixture_decide_approval(
                    &first_run.organization_id,
                    person(11),
                    decide_input(request.request_id(), 101, 1),
                )
                .await
        })
        .await;
    let decided = decided.unwrap();
    assert!(matches!(
        decided.reply,
        ApprovalDecisionReply::SavedDecision { .. }
    ));
    let [offer] = decided.ending_offers.as_slice() else {
        panic!("the decision must offer its ending to run 1");
    };
    let offer = offer.request.clone();
    // Run 2 of the same enrollment registers, which retires run 1 and closes
    // its owed delivery.
    let second_run = ApprovalHolderScope {
        organization_id: first_run.organization_id.clone(),
        run: ApprovalRun {
            enrollment: first_run.run.enrollment.clone(),
            router_run: router_run(0xa1f2),
        },
    };
    let (registered, _) = fixture
        .apply(None, async |store| {
            store
                .register_approval_run(&ApprovalHolderAdmission::for_fixture_scope(&second_run))
                .await
        })
        .await;
    assert_eq!(registered.unwrap().reply, RegisterRunReply::Registered {});
    let closed = ["ended", "closed_without_receipt"];
    let read_delivery =
        "SELECT record_state || ',' || delivery_state FROM approval_lifecycle_requests";
    assert_eq!(
        fixture.inspect_rows(read_delivery).await,
        [closed.join(",")]
    );
    let before = snapshot(&fixture).await;

    // Act: the retired run answers Received, which would settle a live run's
    // closed delivery to received_by_holder.
    let (answered, evidence) = fixture
        .apply(None, async |store| {
            store
                .record_holder_delivery(
                    &ApprovalHolderAdmission::for_fixture_scope(&first_run),
                    offer.clone(),
                    DeliverEndingReply::Received {},
                )
                .await
        })
        .await;

    // Assert: the fence answers before the request lookup, so nothing reads
    // the request, nothing is written and no ending is offered again.
    let answered = answered.unwrap();
    assert!(answered.ending_offers.is_empty());
    assert!(evidence.sql_writes.is_empty(), "{:?}", evidence.sql_writes);
    assert!(
        evidence
            .sql_reads
            .iter()
            .all(|sql| !sql.contains("approval_requests")
                && !sql.contains("approval_lifecycle_requests")),
        "the retired run's answer reached the request: {:?}",
        evidence.sql_reads
    );
    assert_eq!(
        fixture.inspect_rows(read_delivery).await,
        [closed.join(",")]
    );
    assert_eq!(snapshot(&fixture).await, before);
}
