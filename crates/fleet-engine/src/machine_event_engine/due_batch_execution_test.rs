use super::{DueBatchUnit, OrderedRowControl, TimedRowOrder, timed_source_units};
use central_engine_model::{DueEntry, DueRow, InstanceKey, MachineKind, RetirementThreshold};
use central_storage::CorruptReason;
use fleet_contracts::EngineSubject;
use hegel::generators as gs;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Input {
    Ready,
    BadTime,
    MissingKey,
}

fn due_entry(index: usize, input: Input) -> DueEntry {
    let key = InstanceKey(format!("019f0000-0000-7000-8000-{index:012x}"));
    let occurrence_ms = i64::try_from(index).unwrap() * 300_000;
    match input {
        Input::Ready => DueEntry::Due(DueRow {
            key,
            occurrence_ms,
            effective_due_ms: occurrence_ms + 300_000,
        }),
        Input::BadTime => DueEntry::Unreadable {
            key,
            reason: CorruptReason::BadValue {
                column: "occurrence_ms".into(),
            },
        },
        Input::MissingKey => DueEntry::UnreadableSubject {
            reason: CorruptReason::MissingColumn {
                column: "subject_key".into(),
            },
        },
    }
}

fn assert_row_control(control: OrderedRowControl, key: &InstanceKey) {
    assert_eq!(
        (control.attempt_subject)(key.clone()),
        EngineSubject {
            kind: MachineKind("attempt"),
            key: key.clone()
        }
    );
    assert_eq!(
        control.retirement_threshold,
        RetirementThreshold::NOTICE_UNITS
    );
}

fn check_timed_units(inputs: &[Input]) {
    let entries: Vec<_> = inputs
        .iter()
        .copied()
        .enumerate()
        .map(|(index, input)| due_entry(index, input))
        .collect();
    let control = OrderedRowControl {
        attempt_subject: |key| EngineSubject {
            kind: MachineKind("attempt"),
            key,
        },
        retirement_threshold: RetirementThreshold::NOTICE_UNITS,
    };
    let units =
        |order| timed_source_units::<_, ()>(7_u8, MachineKind("source"), order, entries.clone());

    // Reconstruct the named entries from their units. This catches loss, duplication and reordering.
    let concurrent = units(TimedRowOrder::Concurrent(control));
    let reconstructed = concurrent.into_iter().map(|unit| match unit {
        DueBatchUnit::TimedMachineRow(7, MachineKind("source"), row) => DueEntry::Due(row),
        DueBatchUnit::UnreadableTimedRow(MachineKind("source"), actual, key, reason) => {
            assert_row_control(actual, &key);
            DueEntry::Unreadable { key, reason }
        }
        _ => panic!("unexpected concurrent unit for {inputs:?}"),
    });
    let named = entries
        .iter()
        .filter(|entry| !matches!(entry, DueEntry::UnreadableSubject { .. }));
    assert!(
        reconstructed.eq(named.cloned()),
        "concurrent units for {inputs:?}"
    );

    let ordered = units(TimedRowOrder::OneAtATime(control));
    if entries.is_empty() {
        assert!(ordered.is_empty());
    } else {
        let [DueBatchUnit::TimedMachineRowsInOrder(7, MachineKind("source"), actual, batch)] =
            ordered.as_slice()
        else {
            panic!("expected one ordered unit for {inputs:?}");
        };
        assert_eq!(batch, &entries);
        assert_row_control(
            *actual,
            &InstanceKey("019f0000-0000-7000-8000-000000000001".into()),
        );
    }
}

#[test]
fn timed_units_preserve_empty_and_full_mixed_lists() {
    use Input::{BadTime, MissingKey, Ready};
    check_timed_units(&[]);
    check_timed_units(&[MissingKey]);
    check_timed_units(&[BadTime, Ready, MissingKey, Ready].repeat(4));
}

#[test]
fn hegel_timed_units_preserve_order_and_isolate_unreadable_rows() {
    use Input::{BadTime, MissingKey, Ready};
    let mut lengths = [0_usize; 17];
    let mut by_input = [0_usize; 3];
    let mut healthy_after_damage = 0;
    hegel::Hegel::new(|case: hegel::TestCase| {
        let length = case.draw(gs::integers::<usize>().max_value(16));
        let inputs = case.draw(
            gs::vecs(gs::sampled_from(vec![Ready, BadTime, MissingKey]))
                .min_size(length)
                .max_size(length),
        );
        check_timed_units(&inputs);
        lengths[inputs.len()] += 1;
        for (count, variant) in by_input.iter_mut().zip([Ready, BadTime, MissingKey]) {
            *count += inputs.iter().filter(|&&input| input == variant).count();
        }
        if inputs.windows(2).any(|pair| pair == [BadTime, Ready]) {
            healthy_after_damage += 1;
        }
    })
    .settings(hegel::Settings::new().test_cases(1000).seed(Some(167)))
    .run();
    eprintln!(
        "lengths={lengths:?} ready/bad time/missing key={by_input:?} healthy after damage={healthy_after_damage}"
    );
    assert!(lengths.into_iter().all(|count| count > 0));
    assert!(by_input.into_iter().all(|count| count > 0));
    assert!(healthy_after_damage > 0);
}

#[test]
fn attempt_refresh_defers_publication_only_under_the_running_pass() {
    use crate::{DueEntryKey, DueKind, DueTableChange, plan_due_table_change};
    use central_storage::{AlarmUpdate, EngineAlarmPlan};

    let plan = || {
        plan_due_table_change(
            &DueTableChange::RefreshAttempt(DueEntryKey::SourceControl(DueKind::WorkspaceDrain)),
            central_engine_model::EngineTime::UNIX_EPOCH,
        )
        .unwrap()
    };
    let running = super::RunningPass::new(central_engine_model::EngineTime::UNIX_EPOCH);
    let unit = plan().finish(Some(&running));
    let request = plan().finish(None);
    assert_eq!(unit.alarm, AlarmUpdate::Unchanged);
    assert_eq!(
        request.alarm,
        AlarmUpdate::Engine(EngineAlarmPlan::Recompute)
    );
    assert_eq!(unit.statements.len(), 2);
    assert_eq!(request.statements.len(), 2);
}
