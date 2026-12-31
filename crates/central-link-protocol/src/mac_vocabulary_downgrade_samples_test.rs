//! Downgrade-table sample generators (variants from 40) covering every row
//! in every wire location where it can stand for Check C.2.

use serde_json::json;

use super::samples::{SampleIds, call_reply, decode_frame};
use crate::LinkFrame;

pub(super) fn downgrade_sample(ids: &SampleIds, variant: usize) -> (&'static str, LinkFrame) {
    let SampleIds {
        id,
        org,
        machine,
        other,
        ts,
    } = ids;
    let session_ref = json!({ "machineId": machine, "sessionId": "session-a" });
    let wake_error_closed = json!({
        "code": "recipientSessionClosed",
        "stage": "admission",
        "class": { "kind": "invalidRequest", "field": "target" },
        "wakeId": null,
        "deliveryId": null,
        "operationId": other,
        "whatChanged": "nothing",
        "nextAction": "fixRequest"
    });
    let schedule_error_closed = json!({
        "code": "recipientSessionClosed",
        "stage": "admission",
        "class": { "kind": "invalidRequest", "field": "target" },
        "scheduleId": null,
        "runId": null,
        "operationId": other,
        "whatChanged": "nothing",
        "nextAction": "fixRequest"
    });
    let missed_run_closed = json!({
        "runId": other,
        "scheduleId": id,
        "machineId": machine,
        "sessionId": "session-a",
        "state": "missed",
        "retryCount": 0,
        "dueAt": ts,
        "startedAt": null,
        "finishedAt": ts,
        "missedReason": if matches!(variant, 105 | 107) {"centralBusy"} else if variant>=77 {"internalFault"} else {"sessionClosed"},
        "failureSummary": null,
        "updatedAt": ts
    });
    match variant {
        104 => (
            "reply:promoteEphemeralSession",
            call_reply(
                id,
                "promoteEphemeralSession",
                json!(org),
                json!({"result":"promoted"}),
            ),
        ),
        94..=103 => super::schedule_samples::sample(ids, variant),
        90..=93 => {
            let (label, kind, answer) = match variant {
                90 => ("v7:retry", "retryDelivery", "deliveryRetryScheduled"),
                91 => ("v7:discard", "discardDelivery", "retiredDeliveryDiscarded"),
                92 => ("v7:readRetry", "operationShow", "deliveryRetryScheduled"),
                _ => (
                    "v7:readDiscard",
                    "operationShow",
                    "retiredDeliveryDiscarded",
                ),
            };
            let mut value = json!({"kind":answer,"operationId":other,"deliveryId":id});
            if variant >= 92 {
                value = json!({"kind":"operationShown","operationId":other,
                    "status":{"status":"applied","answer":value}});
            }
            (
                label,
                call_reply(
                    id,
                    "wakeCommand",
                    json!(org),
                    json!({
                        "subject":{"kind":kind,"operationId":other,"wakeId":null,
                            "deliveryId":(variant<92).then_some(id),"listFilter":null,"page":null},
                        "result":{"kind":"answered","value":value}
                    }),
                ),
            )
        }
        89 => (
            "downgrade:board_status_and_order",
            decode_frame(json!({
                "kind":"reply","correlationId":id,
                "result":{"kind":"workspace","reply":{"actors":[],"result":{
                    "kind":"done","answer":{"kind":"page","nextCursor":null,"items":[
                        {"kind":"initiative","item":{
                            "initiativeId":id,"name":"Roadmap","description":"Plan",
                            "status":"open","projectIds":[other]
                        }},
                        {"kind":"deliverable","item":{"blocked_by":[],"view":{
                            "status":"open","deliverable":{
                                "deliverableId":id,"projectId":other,"title":"Ship","status":"onHold"
                            }
                        }}}
                    ]}
                }}}
            })),
        ),
        40 => (
            "downgrade:mail_refusal_in_reply",
            decode_frame(json!({
                "kind": "reply", "correlationId": id,
                "result": {
                    "kind": "mail",
                    "reply": {
                        "kind": "refused",
                        "value": { "kind": "recipientSessionClosed", "value": { "target": session_ref } }
                    }
                }
            })),
        ),
        41 => (
            "downgrade:mail_refusal_in_request_status_refused",
            decode_frame(json!({
                "kind": "requestStatusReply", "correlationId": id,
                "result": {
                    "kind": "refused",
                    "value": {
                        "kind": "mail",
                        "reason": { "kind": "recipientSessionClosed", "value": { "target": session_ref } }
                    }
                }
            })),
        ),
        42 => (
            "downgrade:mail_refusal_in_request_status_answered",
            decode_frame(json!({
                "kind": "requestStatusReply", "correlationId": id,
                "result": {
                    "kind": "answered",
                    "value": {
                        "kind": "mail",
                        "reply": {
                            "kind": "refused",
                            "value": { "kind": "recipientSessionClosed", "value": { "target": session_ref } }
                        }
                    }
                }
            })),
        ),
        43 => (
            "downgrade:message_refusal_in_delivery_outcome",
            decode_frame(json!({
                "kind": "deliver",
                "sender": { "kind": "central" },
                "message": {
                    "messageId": id, "sender": { "kind": "central" },
                    "target": session_ref,
                    "body": {
                        "kind": "deliveryOutcome",
                        "messageId": other,
                        "requestId": id,
                        "outcome": { "kind": "refused", "reason": "sessionClosed" }
                    },
                    "state": { "kind": "queued" }, "source": null,
                    "createdAt": ts, "updatedAt": ts
                }
            })),
        ),
        44 => (
            "downgrade:message_refusal_in_message_status_reply",
            decode_frame(json!({
                "kind": "reply", "correlationId": id,
                "result": {
                    "kind": "workspace",
                    "reply": {
                        "actors": [],
                        "result": {
                            "kind": "done",
                            "answer": {
                                "kind": "messageStatus",
                                "status": { "kind": "refused", "reason": "sessionClosed" }
                            }
                        }
                    }
                }
            })),
        ),
        45 => (
            "downgrade:message_refusal_in_request_status_message_status",
            decode_frame(json!({
                "kind": "requestStatusReply", "correlationId": id,
                "result": {
                    "kind": "answered",
                    "value": {
                        "kind": "workspace",
                        "reply": {
                            "actors": [],
                            "result": {
                                "kind": "done",
                                "answer": {
                                    "kind": "messageStatus",
                                    "status": { "kind": "refused", "reason": "sessionClosed" }
                                }
                            }
                        }
                    }
                }
            })),
        ),
        46 => (
            "downgrade:message_refusal_in_message_status_detail",
            call_reply(
                id,
                "messageStatusDetail",
                json!(org),
                json!({
                    "detail": {
                        "status": { "kind": "refused", "reason": "sessionClosed" },
                        "wait": null,
                        "cutoff": ts
                    }
                }),
            ),
        ),
        47 => (
            "downgrade:wake_error_in_wake_command_failed",
            call_reply(
                id,
                "wakeCommand",
                json!(org),
                json!({
                    "subject": {
                        "kind": "send", "operationId": other, "wakeId": null,
                        "deliveryId": null, "listFilter": null, "page": null
                    },
                    "result": { "kind": "failed", "value": wake_error_closed }
                }),
            ),
        ),
        48 => (
            "downgrade:wake_error_in_wake_operation_shown",
            call_reply(
                id,
                "wakeCommand",
                json!(org),
                json!({
                    "subject": {
                        "kind": "operationShow", "operationId": other, "wakeId": null,
                        "deliveryId": null, "listFilter": null, "page": null
                    },
                    "result": {
                        "kind": "answered",
                        "value": {
                            "kind": "operationShown",
                            "operationId": other,
                            "status": { "status": "failed", "error": wake_error_closed }
                        }
                    }
                }),
            ),
        ),
        49 => (
            "downgrade:wake_error_in_wait_wake_first_fire",
            call_reply(
                id,
                "waitWakeFirstFire",
                json!(org),
                json!({
                    "waitId": other, "wakeId": id, "afterCursor": null,
                    "result": { "kind": "failed", "value": {
                        "code": "recipientSessionClosed",
                        "stage": "admission",
                        "class": { "kind": "invalidRequest", "field": "target" },
                        "wakeId": id,
                        "deliveryId": null,
                        "operationId": null,
                        "whatChanged": "nothing",
                        "nextAction": "fixRequest"
                    }}
                }),
            ),
        ),
        50 => (
            "downgrade:schedule_error_in_schedule_command_failed",
            call_reply(
                id,
                "scheduleCommand",
                json!(org),
                json!({
                    "subject": {
                        "kind": "create", "operationId": other, "scheduleId": null,
                        "runId": null, "listFilter": null, "runFilter": null, "page": null
                    },
                    "result": { "kind": "failed", "value": schedule_error_closed }
                }),
            ),
        ),
        51 | 77 | 107 => (
            if variant == 107 {
                "v7:central_busy_listed"
            } else if variant == 77 {
                "v5:internal_fault_listed"
            } else {
                "downgrade:missed_reason_in_runs_listed"
            },
            call_reply(
                id,
                "scheduleCommand",
                json!(org),
                json!({
                    "subject": {
                        "kind": "runsList", "operationId": null, "scheduleId": id,
                        "runId": null, "listFilter": null, "runFilter": null,
                        "page": { "of": "runs", "limit": 10, "afterRunId": null }
                    },
                    "result": {
                        "kind": "answered",
                        "value": {
                            "kind": "runsListed", "limit": 10, "afterRunId": null,
                            "runs": [missed_run_closed], "nextAfterRunId": null
                        }
                    }
                }),
            ),
        ),
        52 | 78 | 105 => (
            if variant == 105 {
                "v7:central_busy"
            } else if variant == 78 {
                "v5:internal_fault_shown"
            } else {
                "downgrade:missed_reason_in_run_shown"
            },
            call_reply(
                id,
                "scheduleCommand",
                json!(org),
                json!({
                    "subject": {
                        "kind": "runShow", "operationId": null, "scheduleId": null,
                        "runId": other, "listFilter": null, "runFilter": null, "page": null
                    },
                    "result": {
                        "kind": "answered",
                        "value": {
                            "kind": "runShown",
                            "run": missed_run_closed,
                            "frozenInstruction": "check"
                        }
                    }
                }),
            ),
        ),
        53 => (
            "reply:closeSession",
            call_reply(
                id,
                "closeSession",
                json!(org),
                json!({ "result": "notAuthorized" }),
            ),
        ),
        54 => (
            "reply:reopenSession",
            call_reply(
                id,
                "reopenSession",
                json!(org),
                json!({ "result": "notAuthorized" }),
            ),
        ),
        55 => (
            "reply:listClosedMachineSessions",
            call_reply(
                id,
                "listClosedMachineSessions",
                json!(org),
                json!({ "sessions": [], "next": null }),
            ),
        ),
        56 => (
            "downgrade:v2_tool_request_waiting",
            call_reply(
                id,
                "readApprovalForSession",
                json!({ "organizationId": org }),
                json!({
                    "kind": "request",
                    "view": {
                        "kind": "providerToolRequest",
                        "requestId": id,
                        "sessionId": other,
                        "offer": {
                            "title": "Run tests",
                            "tool": "run_command",
                            "kind": "execute",
                            "input": { "kind": "reported", "json": "{\"command\":\"cargo test\"}" },
                            "changes": [{ "path": "src/lib.rs", "oldText": "a", "newText": "b" }],
                            "texts": ["Run unit tests"],
                            "locations": [{ "path": "src/lib.rs", "line": 10 }],
                            "attachments": [{ "kind": "resource", "name": "spec.md", "size": 42 }],
                            "options": [
                                { "id": 1, "label": "Allow", "effect": "allow", "lasts": { "kind": "thisRequest" } },
                                { "id": 2, "label": "Decline", "effect": "decline", "lasts": { "kind": "thisRequest" } }
                            ]
                        },
                        "state": { "kind": "waiting", "status": "pending" },
                        "window": {
                            "raisedAt": "2030-01-01T00:00:00Z",
                            "deadline": "2030-01-01T01:00:00Z"
                        }
                    }
                }),
            ),
        ),
        57 => (
            "downgrade:v2_tool_request_ended_giver",
            call_reply(
                id,
                "readApprovalForSession",
                json!({ "organizationId": org }),
                json!({
                    "kind": "request",
                    "view": {
                        "kind": "providerToolRequest",
                        "requestId": id,
                        "sessionId": other,
                        "offer": {
                            "title": "Read file",
                            "tool": null,
                            "kind": "read",
                            "input": { "kind": "notReported" },
                            "changes": [],
                            "texts": [],
                            "locations": [],
                            "attachments": [{ "kind": "terminal", "name": null, "size": null }],
                            "options": [
                                { "id": 1, "label": "Allow", "effect": "allow", "lasts": { "kind": "thisRequest" } }
                            ]
                        },
                        "state": {
                            "kind": "ended",
                            "ending": {
                                "kind": "giver",
                                "decision": {
                                    "by": { "kind": "session", "session": other },
                                    "answer": 1
                                }
                            },
                            "endedAt": format!("2030-01-01T00:{}", ts.get(14..).unwrap_or_else(|| panic!("fixture RFC3339 timestamp includes minutes missing"))),
                            "delivery": { "kind": "receivedByHolder" }
                        },
                        "window": {
                            "raisedAt": "2030-01-01T00:00:00Z",
                            "deadline": "2030-01-01T01:00:00Z"
                        }
                    }
                }),
            ),
        ),
        58 => (
            "downgrade:v2_question_oversized",
            call_reply(
                id,
                "readApprovalForSession",
                json!({ "organizationId": org }),
                json!({
                    "kind": "request",
                    "view": {
                        "kind": "providerQuestion",
                        "requestId": id,
                        "sessionId": other,
                        "offer": {
                            "prompt": "p".repeat(2_005),
                            "fields": [{
                                "kind": "text",
                                "fieldId": 33,
                                "label": "l".repeat(250),
                                "description": "d".repeat(2_005),
                                "required": true
                            }]
                        },
                        "state": { "kind": "waiting", "status": "pending" },
                        "window": {
                            "raisedAt": "2030-01-01T00:00:00Z",
                            "deadline": "2030-01-01T01:00:00Z"
                        }
                    }
                }),
            ),
        ),
        74 => (
            "downgrade:v4_still_waiting_undelivered",
            still_waiting_outcome(ids, json!(null)),
        ),
        75 => (
            "downgrade:v4_still_waiting_delivered",
            still_waiting_outcome(ids, json!(ts)),
        ),
        76 => (
            "downgrade:v4_seven_days_left",
            decode_frame(json!({
                "kind": "deliver", "timeLeft": 604_800_000,
                "sender": { "kind": "central" },
                "message": {
                    "messageId": id, "sender": { "kind": "central" },
                    "target": session_ref,
                    "body": { "kind": "direct", "body": "hello", "delivery": "auto", "replyTo": null },
                    "state": { "kind": "queued" }, "source": null
                }
            })),
        ),
        79..=85 => {
            let cause = [
                "sessionGone",
                "sessionClosed",
                "machineRevoked",
                "generationMismatch",
                "machineNotConnected",
                "retryableRefusal",
                "discarded",
            ][variant - 79];
            (
                cause,
                call_reply(
                    id,
                    "wakeCommand",
                    json!(org),
                    json!({
                    "subject":{"kind":"deliveryShow","operationId":null,"wakeId":null,"deliveryId":other,"listFilter":null,"page":null},
                    "result":{"kind":"answered","value":{"kind":"deliveryShown","delivery":{"deliveryId":other,"wakeId":id,"occurrenceId":id,"coveredThroughAt":ts,"state":"notDelivered","failureReason":cause}}}
                    }),
                ),
            )
        }
        86 => (
            "v5:reconciled",
            call_reply(
                id,
                "wakeCommand",
                json!(org),
                json!({
                "subject":{"kind":"deliveryReconcile","operationId":id,"wakeId":null,"deliveryId":other,"listFilter":null,"page":null},
                "result":{"kind":"answered","value":{"kind":"deliveryReconciled","deliveryId":other,"operationId":id,"evidence":{"kind":"notDelivered"},"state":"notDelivered","failureReason":"machineNotConnected"}}
                }),
            ),
        ),
        87 => (
            "v6:centralVocabulary",
            decode_frame(json!({
                "kind":"welcome", "machineId":machine, "centralTime":ts,
                "effectiveExpiresAt":ts, "centralVocabulary":6
            })),
        ),
        88 => (
            "callMac:machineChangeNotice",
            decode_frame(json!({
                "kind":"callMac", "correlationId":id,
                "request": {"call":"machineChangeNotice","envelope":{
                    "target":{"organizationId":org,"machineId":machine,"enrollmentId":other},
                    "body":{"topic":{"kind":"wakeChanged","wakeId":id}}
                }}
            })),
        ),
        106 => (
            "v7:cadence",
            decode_frame(
                json!({"kind":"reply","correlationId":id,"result":{"kind":"mail","reply":{"kind":"done","value":{"kind":"noticeCadenceSet","cadence":"m10"}}}}),
            ),
        ),

        108 => (
            "v7:retained_cadence",
            decode_frame(json!({
                "kind":"requestStatusReply", "correlationId":id,
                "result":{"kind":"answered","value":{"kind":"mail","reply":{
                    "kind":"done","value":{"kind":"noticeCadenceSet","cadence":"m10"}
                }}}
            })),
        ),
        109 => (
            "fresh:runsList",
            call_reply(
                id,
                "scheduleCommand",
                json!(org),
                json!({
                    "subject":{"kind":"runsList","scheduleId":id,
                        "page":{"of":"runs","limit":10,"afterRunId":null}},
                    "result":{"kind":"answered","value":{
                        "kind":"runsListed","limit":10,"afterRunId":null,"nextAfterRunId":null,
                        "runs":[{"runId":other,"scheduleId":id,"machineId":machine,"sessionId":"anchor",
                            "state":"finished","retryCount":0,"dueAt":ts,"startedAt":ts,"finishedAt":ts,
                            "updatedAt":ts,"runSessionId":"child","runSummary":"done"}]
                    }}
                }),
            ),
        ),
        other => panic!("unexpected downgrade variant index {other}"),
    }
}

fn still_waiting_outcome(ids: &SampleIds, arrived_at: serde_json::Value) -> LinkFrame {
    let SampleIds {
        id,
        machine,
        other,
        ts,
        ..
    } = ids;
    decode_frame(json!({
        "kind": "deliver",
        "sender": { "kind": "central" },
        "message": {
            "messageId": id, "sender": { "kind": "central" },
            "target": { "machineId": machine, "sessionId": "session-a" },
            "body": {
                "kind": "deliveryOutcome",
                "messageId": other,
                "requestId": id,
                "outcome": { "kind": "stillWaiting", "arrivedAt": arrived_at, "cutoff": ts }
            },
            "state": { "kind": "queued" }, "source": null,
            "createdAt": ts, "updatedAt": ts
        }
    }))
}
