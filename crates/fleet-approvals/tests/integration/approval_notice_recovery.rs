//! Compare committed recovery pages with an independent walk, without using a
//! UUID bound, session index, or recovery cursor to compute the expected result.
use super::{
    HOUR, MINUTE, NativeSessionApprovalFixture, SAVED_MS, check_once, first_holder, key, provider,
};
use crate::fixtures::{operation_id, time};
use approval_request_protocol::{
    ApprovalDestination, PassOnApprovalReply, PassOnApprovalRequest, RaiseReply,
};
use fleet_approvals::{
    ActorApprovalSessionFacts, ApprovalApplyingStore, ApprovalApplyingTime,
    ApprovalHolderAdmission, ApprovalNoticeRecovery, approval_renewal_debt::RenewalItem,
};
use fleet_runtime_ports::Clock;
use hegel::{Hegel, Settings, generators as gs};
use workspace_ids::{ApprovalRequestId, CentralSessionId};

type Notice = (ApprovalRequestId, CentralSessionId);

pub(super) async fn recover(fixture: &NativeSessionApprovalFixture) -> Vec<Notice> {
    let mut cursor = None;
    let mut received = Vec::new();
    loop {
        let (result, _) = fixture
            .store
            .apply_on_loan(None, async |loan, commit, ids| {
                let logical = ApprovalApplyingTime::read(loan, fixture.store.clock.now()).await?;
                let mut store = ApprovalApplyingStore::new(
                    &commit,
                    loan,
                    &ActorApprovalSessionFacts,
                    &logical,
                    ids,
                );
                let page = store
                    .recover_machine_notices(&fixture.machine, cursor.as_ref())
                    .await?;
                Ok((page, store.finish_effects()))
            })
            .await;
        let (proof, (page, effects)) = result.unwrap();
        let notices = effects.release(&proof).unwrap().notices;
        for notice in notices {
            let (org, session, id) = notice.into_destination();
            assert_eq!(&org, fixture.machine.organization_id());
            assert_eq!(&session.enrollment.machine_id, fixture.machine.machine_id());
            assert_eq!(
                &session.enrollment.enrollment_id,
                fixture.machine.enrollment_id()
            );
            received.push((id, session.session_id));
        }
        match page {
            ApprovalNoticeRecovery::Page { next: Some(next) } => cursor = Some(next),
            ApprovalNoticeRecovery::Page { next: None } | ApprovalNoticeRecovery::NoneOwed => {
                return received;
            }
        }
    }
}

async fn remember_time(fixture: &NativeSessionApprovalFixture, at: i64) {
    // The saved time belongs to the organization's own row.
    fixture.store.provision_organization().await;
    fixture.store.clock.set_millis(at);
    let (result, _) = fixture
        .store
        .apply_on_loan(None, async |loan, _, _| {
            ApprovalApplyingTime::read(loan, fixture.store.clock.now())
                .await?
                .persist(loan)
                .await?;
            Ok(())
        })
        .await;
    result.unwrap();
}

async fn raise_at(
    fixture: &NativeSessionApprovalFixture,
    number: u16,
    raw: i64,
) -> ApprovalRequestId {
    fixture.store.clock.set_millis(raw);
    let holder = first_holder();
    let request = provider(&key(&holder.run, number), &fixture.requester, "Clock jump");
    let expected = request.request_id().clone();
    let (result, _) = fixture
        .store
        .apply_on_loan(None, async |loan, commit, ids| {
            let logical = ApprovalApplyingTime::read(loan, fixture.store.clock.now()).await?;
            let mut store = ApprovalApplyingStore::new(
                &commit,
                loan,
                &ActorApprovalSessionFacts,
                &logical,
                ids,
            );
            let reply = store
                .raise_from_holder(
                    &ApprovalHolderAdmission::for_fixture_scope(&holder),
                    Box::new(request),
                )
                .await?;
            logical.persist(loan).await?;
            Ok(reply)
        })
        .await;
    let (proof, reply) = result.unwrap();
    assert!(matches!(
        reply.take_fixture_reply(&proof).unwrap(),
        RaiseReply::Receipt { .. }
    ));
    expected
}

async fn pass_at(
    fixture: &NativeSessionApprovalFixture,
    request_id: ApprovalRequestId,
    number: u16,
    raw: i64,
) -> CentralSessionId {
    fixture.store.clock.set_millis(raw);
    let (result, _) = fixture
        .store
        .apply_on_loan(None, async |loan, commit, ids| {
            let admitted = fixture
                .authenticate(
                    loan,
                    &mut central_engine_model::Context {
                        now: time(0),
                        ids: &mut *ids,
                    },
                )
                .await?;
            let logical = ApprovalApplyingTime::read(loan, fixture.store.clock.now()).await?;
            let mut store = ApprovalApplyingStore::new(
                &commit,
                loan,
                &ActorApprovalSessionFacts,
                &logical,
                ids,
            );
            let reply = store
                .pass_on_as_session(
                    &admitted,
                    PassOnApprovalRequest {
                        request_id,
                        operation_id: operation_id(number + 500),
                    },
                )
                .await?;
            logical.persist(loan).await?;
            Ok(reply)
        })
        .await;
    let (proof, reply) = result.unwrap();
    let PassOnApprovalReply::PassedOn {
        to: ApprovalDestination::Session { session_id },
    } = reply.take_fixture_reply(&proof).unwrap()
    else {
        panic!("pass-on did not reach the grandparent");
    };
    session_id
}

// These histories retain both parents on the same active enrollment. Walk
// even the already read destinations, filtering their recorded state in Rust.
async fn walk(fixture: &NativeSessionApprovalFixture) -> Vec<Notice> {
    let rows = fixture.store.inspect_rows(
        "SELECT d.request_id || '|' || d.session_id || '|' || r.record_state || '|' ||
            (d.first_read_at IS NULL) || '|' || d.approval_destination_id || '|' || d.created_at
         FROM approval_request_destinations d JOIN approval_lifecycle_requests r USING(approval_row_id)
         ORDER BY d.approval_destination_id"
    ).await;
    let mut expected = Vec::new();
    for row in rows {
        let fields: Vec<_> = row.split('|').collect();
        let [request, session, state, unread, id, saved] = fields.as_slice() else {
            panic!("invalid fixture row");
        };
        let timestamp = uuid::Uuid::parse_str(id).unwrap().as_u128() >> 80;
        let created = saved
            .parse::<approval_request_protocol::CentralTime>()
            .unwrap()
            .timestamp_millis();
        assert_eq!(
            timestamp,
            u128::try_from(created).unwrap(),
            "wrong destination timestamp"
        );
        if *state == "waiting" && *unread == "1" {
            expected.push((request.parse().unwrap(), session.parse().unwrap()));
        }
    }
    expected
}

async fn compare_both(fixture: &NativeSessionApprovalFixture) -> Vec<Notice> {
    let expected = walk(fixture).await;
    assert!(!expected.is_empty());
    check_once(&fixture.store, vec![], true).await;
    let exclude = |items: &[Notice]| {
        items
            .iter()
            .map(|(id, session)| RenewalItem::Notice(id.clone(), session.clone()))
            .collect()
    };
    check_once(&fixture.store, exclude(&expected), false).await;
    for remaining in 0..expected.len() {
        let mut rest = expected.clone();
        rest.remove(remaining);
        // Leaving only this pair eligible must switch the result back on.
        check_once(&fixture.store, exclude(&rest), true).await;
    }
    assert_eq!(recover(fixture).await, expected);
    expected
}

#[tokio::test]
async fn two_day_rollback_at_first_save_and_pass_on_preserves_both_recovery_paths() {
    let fixture = NativeSessionApprovalFixture::open_with_grandparent().await;
    remember_time(&fixture, SAVED_MS).await;
    let raw = SAVED_MS - 48 * HOUR;
    let request = raise_at(&fixture, 1, raw).await;
    let first = compare_both(&fixture).await;
    assert_eq!(first.len(), 1);
    fixture.store.clock.set_millis(SAVED_MS);
    assert_eq!(compare_both(&fixture).await, first);
    remember_time(&fixture, SAVED_MS + MINUTE).await;
    let session = pass_at(&fixture, request.clone(), 1, raw + MINUTE).await;
    let passed = compare_both(&fixture).await;
    assert!(passed.contains(&(request, session)));
    fixture.store.clock.set_millis(SAVED_MS + 59 * MINUTE);
    assert_eq!(compare_both(&fixture).await, passed);
}

#[test]
fn generated_clock_jumps_match_a_full_walk_after_first_saves_and_pass_ons() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    // Only drawn jumps count here, not the two fixed ones before them.
    let drawn_kinds = std::cell::RefCell::new(std::collections::BTreeSet::new());
    Hegel::new(|case| {
        let mut jumps = vec![(-48 * HOUR, Some(MINUTE)), (2 * MINUTE, Some(-48 * HOUR))];
        for _ in 0..case.draw(gs::integers::<u8>().max_value(3)) {
            // The direction is drawn first: over the whole range, a jump
            // forward would be less than one draw in a hundred.
            let draw = || {
                let (least, most) = if case.draw(gs::booleans()) {
                    (1, 30 * MINUTE)
                } else {
                    (-72 * HOUR, 0)
                };
                case.draw(gs::integers::<i64>().min_value(least).max_value(most))
            };
            let drawn = (draw(), case.draw(gs::booleans()).then(draw));
            let direction = |offset| if offset > 0 { "forward" } else { "back" };
            let mut kinds = drawn_kinds.borrow_mut();
            kinds.insert(("first save", direction(drawn.0)));
            kinds.insert(("pass-on", drawn.1.map_or("none", direction)));
            jumps.push(drawn);
        }
        case.note(&format!("(first save, pass-on) clock offsets: {jumps:?}"));
        runtime.block_on(async {
            let fixture = NativeSessionApprovalFixture::open_with_grandparent().await;
            remember_time(&fixture, SAVED_MS).await;
            for (number, (raise, pass)) in (1_u16..).zip(jumps) {
                let request = raise_at(&fixture, number, SAVED_MS + raise).await;
                if let Some(offset) = pass {
                    pass_at(&fixture, request, number, SAVED_MS + offset).await;
                }
            }
            fixture.store.clock.set_millis(SAVED_MS + 59 * MINUTE);
            compare_both(&fixture).await;
        });
    })
    .settings(Settings::new().test_cases(20).seed(Some(711)))
    .run();
    assert_eq!(
        drawn_kinds.into_inner().into_iter().collect::<Vec<_>>(),
        [
            ("first save", "back"),
            ("first save", "forward"),
            ("pass-on", "back"),
            ("pass-on", "forward"),
            ("pass-on", "none"),
        ]
    );
}

#[tokio::test]
async fn corrupt_notice_at_page_boundary_does_not_hide_either_neighbor() {
    let fixture = NativeSessionApprovalFixture::open().await;
    fixture.store.clock.set_millis(SAVED_MS);
    for number in 1..=103 {
        fixture.raise(number).await;
    }
    let mut expected = walk(&fixture).await;
    assert_eq!(expected.len(), 103);
    expected.remove(99);
    fixture
        .store
        .alter_fixture(
            "UPDATE approval_lifecycle_requests SET contents_digest='damaged'
         WHERE approval_row_id=(SELECT approval_row_id FROM approval_request_destinations
                                ORDER BY approval_destination_id LIMIT 1 OFFSET 99)",
        )
        .await;
    assert_eq!(recover(&fixture).await, expected);
}
