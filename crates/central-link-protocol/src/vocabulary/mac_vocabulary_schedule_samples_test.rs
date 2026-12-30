use super::samples::{SampleIds, call_reply};
use serde_json::json;
pub(super) fn sample(ids: &SampleIds, variant: usize) -> (&'static str, crate::LinkFrame) {
    let SampleIds {
        id,
        org,
        machine,
        other,
        ts,
    } = ids;
    let target = json!({"machineId":machine,"sessionId":"session-a"});
    if variant == 102 {
        let (_, mut frame) = super::samples::baseline_sample(ids, 14);
        let crate::LinkFrame::Data(crate::DataFrame::CallMac { request, .. }) = &mut frame else {
            panic!("expected start")
        };
        let crate::MacCall::StartScheduleRun(start) = request.as_mut() else {
            panic!("expected schedule")
        };
        start.body.fresh_launch = Some(Box::new(crate::schedule_rpc::StartFreshSessionRun {
            endpoint_id: "claude-local".into(),
            working_directory: Some("/work".into()),
            model: Some("example".into()),
            effort: Some("high".into()),
            workspace_id: id.parse().unwrap(),
            parent_central_session_id: other.parse().unwrap(),
            launch_operation_id: id.clone().try_into().unwrap(),
            organization_id: org.clone().try_into().unwrap(),
            enrollment_id: other.clone().try_into().unwrap(),
            create_grant: fleet_identity_protocol::SessionCreateGrant::from_bytes(&[7; 32]),
        }));
        return ("fresh:start", frame);
    }
    if variant == 103 {
        return (
            "fresh:runShow",
            call_reply(
                id,
                "scheduleCommand",
                json!(org),
                json!({
 "subject":{"kind":"runShow","runId":other},
 "result":{"kind":"answered","value":{"kind":"runShown","frozenInstruction":"check","run":{
 "runId":other,"scheduleId":id,"machineId":machine,"sessionId":"anchor","state":"finished","retryCount":0,
 "dueAt":ts,"startedAt":ts,"finishedAt":ts,"updatedAt":ts,"runSessionId":"child","runSummary":"done"}}}}),
            ),
        );
    }
    let creator = json!({"kind":"session","session":target});
    let instruction = json!({"instructionId":id,"revision":if variant==96{2}else{1},"name":"checks","body":"continue","creator":creator});
    let (kind, answer) = match variant {
        94 => (
            "updateTiming",
            json!({"kind":"timingUpdated","operationId":other,"schedule":{"scheduleId":id,"target":target,"threadOwnership":"existingSession","timing":{"kind":"interval","seconds":300},"state":"active","creator":creator,"runTimeoutSeconds":60,"createdAt":ts,"anchorAt":ts,"nextDueAt":ts,"endsAt":{"kind":"none"},"updatedAt":ts}}),
        ),
        95 => (
            "createInstruction",
            json!({"kind":"instructionCreated","operationId":other,"instruction":instruction}),
        ),
        96 => (
            "updateInstructionTemplate",
            json!({"kind":"instructionRevised","operationId":other,"instruction":instruction}),
        ),
        97 => (
            "showInstruction",
            json!({"kind":"instructionShown","instruction":instruction}),
        ),
        98 => (
            "listInstructions",
            json!({"kind":"instructionsListed","instructions":[instruction],"nextAfterInstructionId":null}),
        ),
        99 => (
            "listInstructionRevisions",
            json!({"kind":"revisionsListed","revisions":[instruction],"nextAfterRevision":null}),
        ),
        100 => (
            "export",
            json!({"kind":"exported","scheduleId":id,"jsonl":"{}\n"}),
        ),
        _ => (
            "import",
            json!({"kind":"imported","operationId":other,"scheduleIds":[id]}),
        ),
    };
    (
        kind,
        call_reply(
            id,
            "scheduleCommand",
            json!(org),
            json!({"subject":{"kind":kind,"operationId":matches!(variant,94..=96|101).then_some(other),"scheduleId":matches!(variant,94|100).then_some(id),"runId":null,"listFilter":null,"runFilter":null,"page":null},"result":{"kind":"answered","value":answer}}),
        ),
    )
}
