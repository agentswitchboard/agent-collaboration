use super::*;
use hegel::generators as gs;

#[test]
fn raw_progress_skips_only_prewrite_corruption() {
    let mut reach = [0usize; 6];
    hegel::Hegel::new(|case: hegel::TestCase| {
        let inputs = case.draw(
            gs::vecs(gs::integers::<u8>().max_value(5))
                .min_size(1)
                .max_size(105),
        );
        let mut cursor: Option<ApprovalNoticeCursor> = None;
        let expected_stop = inputs.iter().position(|kind| *kind >= 3);
        let mut stopped = None;
        for (index, kind) in inputs.iter().enumerate() {
            let key = format!("019f0000-0000-7000-8000-{index:012x}");
            let raw = if *kind == 1 {
                format!("{key}-bad")
            } else {
                key.clone()
            };
            if let Some(prior) = &cursor {
                assert!(prior.0 < raw);
            }
            let inspection = match kind {
                0 => NoticeRowInspection::Action(NoticeRowAction::Skip),
                1 => NoticeRowInspection::RowFailure(corrupt("destination").into()),
                3 => NoticeRowInspection::RowFailure(ApprovalApplyFailure::Store(
                    StoreFailure::Unavailable,
                )),
                5 => NoticeRowInspection::ScopeViolation(corrupt(
                    "approval_request_destinations.notice_scope",
                )),
                _ => NoticeRowInspection::Action(NoticeRowAction::ExpireDeadline {
                    row_id: ApprovalRequestRowId::parse(&key).unwrap(),
                    deadline: CentralTime::from_timestamp_millis(1).unwrap(),
                }),
            };
            let result =
                fold_notice_recovery_step(&mut cursor, &raw, RecoveryStep::Inspect(inspection));
            assert_eq!(cursor.as_ref().unwrap().0, raw);
            reach[usize::from(*kind)] += 1;
            match result {
                Ok(NoticeRowAction::Skip) => assert!(*kind <= 1),
                Ok(NoticeRowAction::ExpireDeadline { .. }) => {
                    let applied = if *kind == 4 {
                        Err(corrupt("deadline").into())
                    } else {
                        Ok(())
                    };
                    let outcome = fold_notice_recovery_step(
                        &mut cursor,
                        &raw,
                        RecoveryStep::Applied(applied),
                    );
                    if *kind == 4 {
                        assert!(matches!(
                            outcome,
                            Err(ApprovalApplyFailure::Store(StoreFailure::Corrupt { .. }))
                        ));
                        stopped = Some(index);
                        break;
                    }
                    assert!(matches!(outcome, Ok(NoticeRowAction::Skip)));
                }
                Err(ApprovalApplyFailure::Store(StoreFailure::Unavailable)) => {
                    assert_eq!(*kind, 3);
                    stopped = Some(index);
                    break;
                }
                Err(ApprovalApplyFailure::Store(failure @ StoreFailure::Corrupt { .. })) => {
                    assert_eq!(*kind, 5);
                    assert_eq!(
                        failure,
                        corrupt("approval_request_destinations.notice_scope")
                    );
                    stopped = Some(index);
                    break;
                }
                _ => panic!("unexpected recovery outcome"),
            }
        }
        assert_eq!(stopped, expected_stop);
    })
    .settings(hegel::Settings::new().test_cases(2000).seed(Some(16707)))
    .run();
    eprintln!(
        "approval reach [skip, corrupt read, expired, unavailable, corrupt write, scope violation] {reach:?}"
    );
    assert!(reach.into_iter().all(|n| n > 0));
}
