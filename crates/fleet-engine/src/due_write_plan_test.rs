use crate::{
    DueEntryKey, DueItemKey, DueKind, DueOwnerTiming, DueTableChange, DueWritePlan,
    plan_due_table_change,
};
use central_engine_model::{EngineTime, InstanceKey};
use central_storage::{AlarmUpdate, EngineAlarmPlan};

#[test]
fn only_removing_an_item_can_leave_the_request_alarm_alone() {
    let now = EngineTime::from_timestamp_millis(300_000).unwrap();
    let key = DueItemKey {
        kind: DueKind::WorkspaceDrain,
        subject: InstanceKey("workspace".into()),
    };
    let timing = DueOwnerTiming::at(key.clone(), now).unwrap();
    let remove = || plan_due_table_change(&DueTableChange::RemoveItem(key.clone()), now).unwrap();
    assert_eq!(remove().finish(None).alarm, AlarmUpdate::Unchanged);
    for change in [
        DueTableChange::PublishItem(timing.clone()),
        DueTableChange::PublishInsertedItem(timing),
        DueTableChange::RefreshAttempt(DueEntryKey::Item(key.clone())),
        DueTableChange::RefreshAttempt(DueEntryKey::SourceControl(key.kind)),
    ] {
        let mut plan = DueWritePlan::default();
        plan.append(plan_due_table_change(&change, now).unwrap());
        plan.append(remove());
        let batch = plan.finish(None);
        assert_eq!(batch.alarm, AlarmUpdate::Engine(EngineAlarmPlan::Recompute));
        assert_eq!(
            batch.statements.len(),
            if matches!(
                change,
                DueTableChange::RefreshAttempt(DueEntryKey::SourceControl(_))
            ) {
                3
            } else {
                2
            }
        );
    }
}
