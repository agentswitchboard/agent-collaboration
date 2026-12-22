//! Store counterexamples for the People pages' selections (guard map G55, G96).
//!
//! A page first asks for one expired row, then selects the visible rows. The expired and
//! visible tests change the ending time of the one row a selection returns, so the selection
//! disagrees with the retention cutoff it was built from. The filter and cursor tests fill a
//! page with rows only the selection's own filter or cursor keeps off it.
use std::num::NonZeroU16;

use approval_request_protocol::{ApprovalListFilter, ApprovalListReply, RaiseReply, StopReply};
use central_storage::{CorruptReason, StoreFailure};
use fleet_approvals::{
    ApprovalApplyFailure, ApprovalHolderAdmission, ApprovalHolderScope, PersonApprovalStoreReply,
    apply_person_command,
};
use fleet_signin::{
    admit_person_link_approval,
    approval_person_commands::{ApprovalListRequest, ApprovalPersonOperation},
};

use super::{
    approval_atomicity_person::{
        apply_person, first_page, gateway, person_attachment, second_machine,
    },
    approval_store_cases::{fixture_with_owner, raise_and_commit},
    fixtures::{HOUR, key, person_id, provider, provider_stop},
    native_approval_store::{NativeApprovalStoreFixture, ReadCellFault},
};

const DAY: i64 = 24 * HOUR;
const PEOPLE_PAGE: &str = include_str!("../../src/queries/read_person_approval_request_page.sql");

/// A request raised and stopped at `at`, so it is ended and retained until `at` plus 60 days.
async fn stopped_at(at: i64) -> (NativeApprovalStoreFixture, ApprovalHolderScope) {
    let (fixture, holder, requester) = fixture_with_owner().await;
    fixture.clock.set_millis(at);
    let request = provider(&key(&holder.run, 1), &requester, "Paged ending");
    raise_and_stop(&fixture, &holder, &request).await;
    (fixture, holder)
}

async fn raise_and_stop(
    fixture: &NativeApprovalStoreFixture,
    holder: &ApprovalHolderScope,
    request: &approval_request_protocol::Raise,
) {
    assert!(matches!(
        raise_and_commit(fixture, holder, request).await.0,
        RaiseReply::Receipt { .. }
    ));
    let (stopped, _) = fixture
        .apply(None, async |store| {
            store
                .stop_from_holder(
                    &ApprovalHolderAdmission::for_fixture_scope(holder),
                    provider_stop(request),
                )
                .await
        })
        .await;
    assert!(matches!(
        stopped.map(|committed| committed.reply),
        Ok(StopReply::Stands { .. })
    ));
}

/// Lists every People request with `fault` applied, returning whether the page was built.
async fn list_with_fault(
    fixture: &NativeApprovalStoreFixture,
    holder: &ApprovalHolderScope,
    fault: ReadCellFault,
) -> Result<(), ApprovalApplyFailure> {
    let attachment = person_attachment(fixture, holder).await;
    let command = ApprovalPersonOperation::List(ApprovalListRequest {
        limit: Default::default(),
        organization: holder.organization_id.clone(),
        filter: ApprovalListFilter::All,
        cursor: None,
        session_id: None,
    });
    fixture
        .apply_on_loan_with_read_fault(fault, async |loan, commit, ids| {
            let admitted = admit_person_link_approval(&attachment, command.clone(), loan)
                .await?
                .expect("the person must be admitted on the applying loan");
            apply_person_command(admitted, &commit, ids).await?;
            Ok(())
        })
        .await
        .map(|_| ())
}

fn corrupt_column(result: &Result<(), ApprovalApplyFailure>, column: &str) -> bool {
    matches!(
        result,
        Err(ApprovalApplyFailure::Store(StoreFailure::Corrupt {
            reason: CorruptReason::BadValue { column: found },
        })) if found == column
    )
}

#[tokio::test]
async fn gateway_skips_a_foreign_expired_cutoff_and_checks_the_selected_machine_before_observing() {
    let (fixture, holder) = stopped_at(0).await;
    fixture.clock.set_millis(61 * DAY);
    let web = person_attachment(&fixture, &holder).await;
    let foreign = second_machine(&holder);
    let command = first_page(&holder);
    let (result, evidence) = apply_person(&fixture, None, &gateway(&web, &foreign), &command).await;
    let (proof, output) = result.unwrap();
    let PersonApprovalStoreReply::List(reply) = output.reply else {
        panic!("expected page")
    };
    assert!(
        matches!(reply.take_fixture_reply(&proof).unwrap(), ApprovalListReply::Page { items, next: None } if items.is_empty())
    );
    assert!(evidence.sql_writes.is_empty());

    let pinned = gateway(&web, &holder);
    let fault = ReadCellFault::text(
        PEOPLE_PAGE,
        0,
        "machine_id",
        foreign.run.enrollment.machine_id.as_str(),
    );
    let result = fixture
        .apply_on_loan_with_read_fault(fault, async |loan, commit, ids| {
            let admitted = admit_person_link_approval(&pinned, command.clone(), loan)
                .await?
                .unwrap();
            apply_person_command(admitted, &commit, ids).await?;
            Ok(())
        })
        .await
        .map(|_| ());
    assert!(corrupt_column(&result, "approval_requests.machine_id"));
}

#[tokio::test]
async fn an_expired_selection_that_is_still_retained_is_corrupt() {
    // Arrange: the ending at time 0 has passed its cutoff; the expired read reports an
    // ending one day before now instead.
    let (fixture, holder) = stopped_at(0).await;
    fixture.clock.set_millis(61 * DAY);
    let fault = ReadCellFault::text(PEOPLE_PAGE, 0, "ended_at", "1970-03-02T00:00:00.000Z");

    // Act
    let page = list_with_fault(&fixture, &holder, fault).await;

    // Assert
    assert!(
        corrupt_column(&page, "approval_requests.expired_page"),
        "a page was built although its expired selection is still retained: {page:?}"
    );
}

#[tokio::test]
async fn a_visible_selection_past_its_cutoff_is_corrupt() {
    // Arrange: the ending at day 61 is retained; the visible read reports an ending at time 0.
    let (fixture, holder) = stopped_at(61 * DAY).await;
    let fault = ReadCellFault::text(PEOPLE_PAGE, 1, "ended_at", "1970-01-01T00:00:00.000Z");

    // Act
    let page = list_with_fault(&fixture, &holder, fault).await;

    // Assert
    assert!(
        corrupt_column(&page, "approval_requests.visible_page"),
        "a page was built from a visible selection past its cutoff: {page:?}"
    );
}

#[tokio::test]
async fn a_waiting_people_page_selects_only_waiting_requests() {
    // Arrange: one waiting request, listed after 101 newer ended ones: more than a page.
    let (fixture, holder, requester) = fixture_with_owner().await;
    let waiting = provider(&key(&holder.run, 1), &requester, "Still waiting");
    assert!(matches!(
        raise_and_commit(&fixture, &holder, &waiting).await.0,
        RaiseReply::Receipt { .. }
    ));
    for number in 2..=102 {
        let ended = provider(&key(&holder.run, number), &requester, "Ended first");
        raise_and_stop(&fixture, &holder, &ended).await;
    }
    let attachment = person_attachment(&fixture, &holder).await;
    let command = ApprovalPersonOperation::List(ApprovalListRequest {
        limit: Default::default(),
        organization: holder.organization_id.clone(),
        filter: ApprovalListFilter::Waiting,
        cursor: None,
        session_id: None,
    });

    // Act
    let (listed, _) = apply_person(&fixture, None, &attachment, &command).await;

    // Assert
    let (proof, output) = listed.unwrap();
    let PersonApprovalStoreReply::List(reply) = output.reply else {
        panic!("expected a People list");
    };
    let page = reply.take_fixture_reply(&proof).unwrap();
    assert!(
        matches!(&page, ApprovalListReply::Page { items, next: None } if items.len() == 1),
        "a waiting People page selected ended requests: {page:?}"
    );
}

#[tokio::test]
async fn a_people_page_after_a_cursor_starts_after_it() {
    // Arrange: three waiting People requests, read one per page.
    let (fixture, holder, requester) = fixture_with_owner().await;
    for number in 1..=3 {
        let raise = provider(&key(&holder.run, number), &requester, "Paged request");
        assert!(matches!(
            raise_and_commit(&fixture, &holder, &raise).await.0,
            RaiseReply::Receipt { .. }
        ));
    }
    let page = async |after| {
        let (listed, _) = fixture
            .apply(None, async |store| {
                store
                    .fixture_list_person_approvals(
                        &holder.organization_id,
                        &person_id(11),
                        after,
                        NonZeroU16::new(1).unwrap(),
                    )
                    .await
            })
            .await;
        listed.unwrap().reply
    };
    let first = page(None).await;
    let cursor = first
        .next_after
        .clone()
        .expect("a full page names its cursor");

    // Act
    let second = page(Some(&cursor)).await;

    // Assert
    assert_ne!(
        second.requests, first.requests,
        "a People page after a cursor repeated the cursor's request"
    );
}
