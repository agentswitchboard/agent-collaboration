#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]

use serde_json::{Value, json};

pub(super) fn valid_schedule_outputs() -> impl Iterator<Item = (&'static str, Value)> {
    let schedule_id = "019a0000-0000-7000-8000-000000000001";
    let operation_id = "019a0000-0000-7000-8000-000000000002";
    let run_id = "019a0000-0000-7000-8000-000000000003";
    let at = "2026-11-23T02:00:00Z";
    let machine_id = "019a0000-0000-7000-8000-000000000005";
    let target = json!({"machineId":machine_id,"sessionId":"fixture"});
    let active = json!({
        "scheduleId":schedule_id,"target":target,"threadOwnership":"existingSession",
        "timing":{"kind":"interval","seconds":300},"runTimeoutSeconds":3600,"state":"active",
        "creator":{"kind":"session","session":target},"createdAt":at,"anchorAt":at,
        "nextDueAt":at,"endsAt":{"kind":"none"},"updatedAt":at
    });
    let instruction = json!({"instructionId":run_id,"name":"checks","body":"check the job","revision":1,"creator":{"kind":"session","session":target}});
    let mut disabled = active.clone();
    disabled["state"] = json!("disabled");
    disabled["nextDueAt"] = Value::Null;
    let run = json!({
        "runId":run_id,"scheduleId":schedule_id,"machineId":machine_id,"sessionId":"fixture",
        "state":"finished","retryCount":0,"dueAt":at,"startedAt":at,"finishedAt":at,
        "missedReason":null,"failureSummary":null,"updatedAt":at
    });
    [
        ("schedule_create_instruction",json!({"kind":"instructionCreated","operationId":operation_id,"instruction":instruction})),
        ("schedule_update_instruction_template",json!({"kind":"instructionRevised","operationId":operation_id,"instruction":instruction})),
        ("schedule_show_instruction",json!({"kind":"instructionShown","instruction":instruction})),
        ("schedule_list_instructions",json!({"kind":"instructionsListed","instructions":[instruction]})),
        ("schedule_list_instruction_revisions",json!({"kind":"revisionsListed","revisions":[instruction]})),
        ("schedule_export",json!({"kind":"exported","scheduleId":schedule_id,"jsonl":"{}\n"})),
        ("schedule_import",json!({"kind":"imported","operationId":operation_id,"scheduleIds":[schedule_id]})),
        ("schedule_create", json!({"kind":"created","operationId":operation_id,"schedule":active})),
        ("schedule_list", json!({"kind":"listed","limit":50,"afterScheduleId":null,"schedules":[active],"nextAfterScheduleId":null})),
        ("schedule_show", json!({"kind":"shown","schedule":active,"instruction":"check the job"})),
        ("schedule_update_instruction", json!({"kind":"instructionUpdated","operationId":operation_id,"schedule":active})),
        ("schedule_update_timing", json!({"kind":"timingUpdated","operationId":operation_id,"schedule":active})),
        ("schedule_update_timeout", json!({"kind":"timeoutUpdated","operationId":operation_id,"schedule":active})),
        ("schedule_disable", json!({"kind":"disabled","operationId":operation_id,"schedule":disabled})),
        ("schedule_enable", json!({"kind":"enabled","operationId":operation_id,"schedule":active})),
        ("schedule_runs_list", json!({"kind":"runsListed","limit":50,"afterRunId":null,"runs":[run],"nextAfterRunId":null})),
        ("schedule_run_show", json!({"kind":"runShown","run":run,"frozenInstruction":"check the job"})),
    ].into_iter().map(|(name, answer)| (name, json!({"kind":"returned","value":answer})))
}
