use super::{ApplyingRequestFailure, enrichment_failure_result};
use central_storage::{AlarmPublicationFailure, CorruptReason, StoreFailure};
use workspace_model::WorkspaceResult;

fn assert_contained(error: StoreFailure) {
    assert!(matches!(
        enrichment_failure_result(error.clone(), false),
        Ok(WorkspaceResult::CentralUnavailable)
    ));
    assert!(matches!(
        enrichment_failure_result(error, true),
        Ok(WorkspaceResult::OutcomeUnknown)
    ));
}

#[test]
fn enrichment_distinguishes_a_read_from_a_durable_answer() {
    assert_contained(StoreFailure::Unavailable);
    assert_contained(StoreFailure::AnswerLost);
    assert_contained(StoreFailure::Corrupt {
        reason: CorruptReason::BadValue {
            column: "missing actor identity".into(),
        },
    });
}

#[test]
fn enrichment_contains_every_corrupt_reason_regardless_of_column() {
    hegel::Hegel::new(|case: hegel::TestCase| {
        let column: String = case.draw(hegel::generators::text());
        for reason in [
            CorruptReason::MissingColumn {
                column: column.clone(),
            },
            CorruptReason::UnknownKind {
                column: column.clone(),
            },
            CorruptReason::BadValue { column },
        ] {
            assert_contained(StoreFailure::Corrupt { reason });
        }
    })
    .settings(hegel::Settings::new().test_cases(2000))
    .run();
}

#[test]
fn enrichment_preserves_the_alarm_publication_error() {
    for reason in [
        AlarmPublicationFailure::ClockUnavailable,
        AlarmPublicationFailure::EarliestDueOutOfRange,
        AlarmPublicationFailure::NowOutOfRange,
        AlarmPublicationFailure::NoLaterGridMark,
    ] {
        for durable_answer in [false, true] {
            let error = StoreFailure::AlarmUnpublishable { reason };
            assert!(matches!(
                enrichment_failure_result(error.clone(), durable_answer),
                Err(ApplyingRequestFailure::Store(observed)) if observed == error
            ));
        }
    }
}
