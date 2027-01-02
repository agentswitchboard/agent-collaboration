//! Baseline `ToRouter` frame, production `MacCall`, and `MacCentralCallReply`
//! sample generators (variants 0..40) for Check C.2.

use hegel::{TestCase, generators as gs};
use serde_json::{Value, json};

use crate::{FrameDirection, LinkFrame, decode_text};

pub(super) struct SampleIds {
    pub id: String,
    pub org: String,
    pub machine: String,
    pub other: String,
    pub ts: String,
}

impl SampleIds {
    pub fn fixed() -> Self {
        Self {
            id: "019f0000-0000-7000-8000-000001000001".to_owned(),
            org: "019f0000-0000-7000-8000-000002000001".to_owned(),
            machine: "019f0000-0000-7000-8000-000003000001".to_owned(),
            other: "019f0000-0000-7000-8000-000004000001".to_owned(),
            ts: "2030-01-01T00:05:00Z".to_owned(),
        }
    }

    pub fn draw(case: &TestCase) -> Self {
        Self {
            id: uuid(case, 1),
            org: uuid(case, 2),
            machine: uuid(case, 3),
            other: uuid(case, 4),
            ts: grid_ts(case),
        }
    }
}

fn uuid(case: &TestCase, salt: u32) -> String {
    let tail = case.draw(gs::integers::<u32>().min_value(1).max_value(0x00ff_ffff));
    let combined = u64::from(salt) << 24 | u64::from(tail);
    format!("019f0000-0000-7000-8000-{combined:012x}")
}

fn grid_ts(case: &TestCase) -> String {
    let slot = case.draw(gs::integers::<u32>().min_value(0).max_value(287));
    let hour = slot / 12;
    let minute = (slot % 12) * 5;
    format!("2030-01-01T{hour:02}:{minute:02}:00Z")
}

pub(super) fn decode_frame(wire: Value) -> LinkFrame {
    let text = serde_json::to_string(&wire).unwrap();
    decode_text(&text, FrameDirection::ToRouter)
        .unwrap_or_else(|error| panic!("generated fixture invalid ({error}): {text}"))
}

pub(super) fn call_reply(id: &str, call: &str, target: Value, body: Value) -> LinkFrame {
    decode_frame(json!({
        "kind": "centralCallReply",
        "correlationId": id,
        "result": {
            "kind": "answered",
            "reply": {
                "call": call,
                "envelope": { "target": target, "body": body }
            }
        }
    }))
}

pub(super) fn mac_call(id: &str, call: &str, target: Value, body: Value) -> LinkFrame {
    decode_frame(json!({
        "kind": "callMac",
        "correlationId": id,
        "request": {
            "call": call,
            "envelope": { "target": target, "body": body }
        }
    }))
}

pub(super) fn baseline_sample(ids: &SampleIds, variant: usize) -> (&'static str, LinkFrame) {
    let SampleIds {
        id,
        org,
        machine,
        other,
        ts,
    } = ids;
    let session_ref = json!({ "machineId": machine, "sessionId": "session-a" });
    match variant {
        // 13 top-level ToRouter frames
        0 => ("frame:pong", LinkFrame::Pong),
        1 => (
            "frame:welcome",
            decode_frame(json!({
                "kind": "welcome", "machineId": machine,
                "centralTime": ts, "effectiveExpiresAt": ts
            })),
        ),
        2 => (
            "frame:reply",
            decode_frame(json!({
                "kind": "reply", "correlationId": id,
                "result": { "kind": "mail", "reply": { "kind": "centralUnavailable" } }
            })),
        ),
        3 => (
            "frame:requestStatusReply",
            decode_frame(json!({
                "kind": "requestStatusReply", "correlationId": id,
                "result": { "kind": "notFound" }
            })),
        ),
        4 => (
            "frame:deliver",
            decode_frame(json!({
                "kind": "deliver", "timeLeft": 1500,
                "sender": { "kind": "central" },
                "message": {
                    "messageId": id, "sender": { "kind": "central" },
                    "target": session_ref,
                    "body": { "kind": "direct", "body": "hello", "delivery": "auto", "replyTo": null },
                    "state": { "kind": "queued" }, "source": null
                }
            })),
        ),
        5 => (
            "frame:receiptResults",
            decode_frame(json!({
                "kind": "receiptResults", "correlationId": id,
                "results": ["recorded"]
            })),
        ),
        6 => (
            "frame:centralCallReply",
            decode_frame(json!({
                "kind": "centralCallReply", "correlationId": id,
                "result": { "kind": "refused", "reason": { "kind": "centralFault" } }
            })),
        ),
        7 => (
            "frame:machineTokenRenewal",
            decode_frame(json!({
                "kind": "machineTokenRenewal", "correlationId": id,
                "result": { "kind": "renewed", "effectiveExpiresAt": ts, "centralTime": ts }
            })),
        ),
        8 => (
            "frame:ticketAuthorityRefused",
            decode_frame(json!({
                "kind": "ticketAuthorityRefused", "syncId": id,
                "reason": { "kind": "unavailable" }
            })),
        ),
        9 => (
            "frame:revocationSyncChunk",
            decode_frame(json!({
                "kind": "revocationSyncChunk", "syncId": id, "snapshotSeq": 1,
                "chunkIndex": 0, "isLastChunk": true, "ticketKeys": [], "floors": []
            })),
        ),
        10 => (
            "frame:revocationPush",
            decode_frame(json!({
                "kind": "revocationPush", "syncId": id, "streamSeq": 1,
                "delta": {
                    "kind": "floor",
                    "floor": { "kind": "organization", "revision": 1, "admits": true }
                }
            })),
        ),
        11 => (
            "frame:revocationSyncReady",
            decode_frame(json!({
                "kind": "revocationSyncReady", "syncId": id, "lastStreamSeq": 1, "readyDurableSeq": 1
            })),
        ),
        // 5 production MacCall variants
        12 => (
            "callMac:deliverEnding",
            mac_call(
                id,
                "deliverEnding",
                json!({ "organizationId": org, "machineId": machine, "enrollmentId": other, "routerRun": id }),
                json!({
                    "requestId": id,
                    "contentsDigest": "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
                    "ending": { "kind": "providerApproval", "ending": { "kind": "timedOut" } }
                }),
            ),
        ),
        13 => (
            "callMac:approvalNotice",
            mac_call(
                id,
                "approvalNotice",
                json!({ "organizationId": org, "machineId": machine, "enrollmentId": other, "sessionId": id }),
                json!({ "requestId": id }),
            ),
        ),
        14 => (
            "callMac:startScheduleRun",
            mac_call(
                id,
                "startScheduleRun",
                json!({ "organizationId": org, "machineId": machine }),
                json!({
                    "runId": other, "scheduleId": id, "attempt": 0, "dueAt": ts,
                    "machineId": machine, "sessionId": "session-a",
                    "frozenInstruction": "run check", "runTimeoutSeconds": 60,
                    "openIfUnloaded": true
                }),
            ),
        ),
        15 => (
            "callMac:createSession",
            mac_call(
                id,
                "createSession",
                json!({ "organizationId": org, "machineId": machine, "enrollmentId": other }),
                json!({
                    "operationId": id,
                    "grant": "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
                    "workspaceId": other,
                    "agentProgram": "codex",
                    "workingDirectory": "/tmp/work",
                    "access": "workspaceWrite",
                    "mode": "plan",
                    "creator": { "kind": "person", "personId": org }
                }),
            ),
        ),
        16 => (
            "callMac:sessionAdmissionApproved",
            mac_call(
                id,
                "sessionAdmissionApproved",
                json!({ "organizationId": org, "machineId": machine, "enrollmentId": other }),
                json!({ "approvalId": id }),
            ),
        ),
        // Existing v0 MacCentralCallReply variants (23)
        17 => (
            "reply:registerRun",
            call_reply(
                id,
                "registerRun",
                json!({ "organizationId": org }),
                json!({ "kind": "registered" }),
            ),
        ),
        18 => (
            "reply:raise",
            call_reply(
                id,
                "raise",
                json!({ "organizationId": org }),
                json!({ "kind": "sessionEnded" }),
            ),
        ),
        19 => (
            "reply:stop",
            call_reply(
                id,
                "stop",
                json!({ "organizationId": org }),
                json!({ "kind": "notVisible" }),
            ),
        ),
        20 => (
            "reply:listApprovalsForSession",
            call_reply(
                id,
                "listApprovalsForSession",
                json!({ "organizationId": org }),
                json!({ "kind": "page", "items": [], "next": null }),
            ),
        ),
        21 => (
            "reply:readApprovalForSession",
            call_reply(
                id,
                "readApprovalForSession",
                json!({ "organizationId": org }),
                json!({ "kind": "notVisible" }),
            ),
        ),
        22 => (
            "reply:decideApprovalAsSession",
            call_reply(
                id,
                "decideApprovalAsSession",
                json!({ "organizationId": org }),
                json!({ "kind": "notVisible" }),
            ),
        ),
        23 => (
            "reply:passOnApproval",
            call_reply(
                id,
                "passOnApproval",
                json!({ "organizationId": org }),
                json!({ "kind": "notVisible" }),
            ),
        ),
        24 => (
            "reply:readMachineWorkspaces",
            call_reply(
                id,
                "readMachineWorkspaces",
                json!(org),
                json!({ "result": "answered", "workspaces": [] }),
            ),
        ),
        25 => (
            "reply:checkSessionStartEligibility",
            call_reply(
                id,
                "checkSessionStartEligibility",
                json!(org),
                json!({ "result": "refused", "reason": { "kind": "workspaceNotAllowed" } }),
            ),
        ),
        26 => (
            "reply:registerFleetSession",
            call_reply(
                id,
                "registerFleetSession",
                json!(org),
                json!({ "result": "refused", "reason": { "kind": "workspaceNotAllowed" } }),
            ),
        ),
        27 => (
            "reply:endFleetSession",
            call_reply(
                id,
                "endFleetSession",
                json!(org),
                json!({ "result": "noSuchSession" }),
            ),
        ),
        28 => (
            "reply:endedSessionsSince",
            call_reply(
                id,
                "endedSessionsSince",
                json!(org),
                json!({ "sessions": [], "next": null }),
            ),
        ),
        29 => (
            "reply:updateSessionTitle",
            call_reply(
                id,
                "updateSessionTitle",
                json!(org),
                json!({ "result": "applied", "titleSeq": 1 }),
            ),
        ),
        30 => (
            "reply:createSession",
            call_reply(
                id,
                "createSession",
                json!(org),
                json!({ "result": "refused", "reason": { "kind": "machineOffline" } }),
            ),
        ),
        31 => (
            "reply:reattachSession",
            call_reply(
                id,
                "reattachSession",
                json!(org),
                json!({ "result": "refused", "reason": { "kind": "authorizationNotFound" } }),
            ),
        ),
        32 => (
            "reply:reportMessageWaits",
            call_reply(id, "reportMessageWaits", json!(org), json!({})),
        ),
        33 => (
            "reply:messageStatusDetail",
            call_reply(
                id,
                "messageStatusDetail",
                json!(org),
                json!({ "detail": null }),
            ),
        ),
        34 => (
            "reply:wakeCommand",
            call_reply(
                id,
                "wakeCommand",
                json!(org),
                json!({
                    "subject": {
                        "kind": "list", "operationId": null, "wakeId": null,
                        "deliveryId": null, "listFilter": null,
                        "page": { "of": "wakes", "limit": 10, "afterWakeId": null }
                    },
                    "result": {
                        "kind": "answered",
                        "value": {
                            "kind": "listed", "limit": 10, "afterWakeId": null,
                            "wakes": [], "nextAfterWakeId": null
                        }
                    }
                }),
            ),
        ),
        35 => (
            "reply:scheduleCommand",
            call_reply(
                id,
                "scheduleCommand",
                json!(org),
                json!({
                    "subject": {
                        "kind": "list", "operationId": null, "scheduleId": null,
                        "runId": null, "listFilter": null, "runFilter": null,
                        "page": { "of": "schedules", "limit": 10, "afterScheduleId": null }
                    },
                    "result": {
                        "kind": "answered",
                        "value": {
                            "kind": "listed", "limit": 10, "afterScheduleId": null,
                            "schedules": [], "nextAfterScheduleId": null
                        }
                    }
                }),
            ),
        ),
        36 => (
            "reply:reportScheduleRunOutcome",
            call_reply(
                id,
                "reportScheduleRunOutcome",
                json!(org),
                json!({
                    "runId": other, "attempt": 0, "reportKind": "turnFinished",
                    "result": { "kind": "recorded" }
                }),
            ),
        ),
        37 => (
            "reply:waitWakeFirstFire",
            call_reply(
                id,
                "waitWakeFirstFire",
                json!(org),
                json!({
                    "waitId": other, "wakeId": id, "afterCursor": null,
                    "result": { "kind": "answered", "value": { "kind": "paused" } }
                }),
            ),
        ),
        38 => (
            "reply:keepWarmCommand",
            call_reply(
                id,
                "keepWarmCommand",
                json!(org),
                json!({
                    "result": { "kind": "answered", "answer": { "kind": "cleared", "cleared": false } }
                }),
            ),
        ),
        39 => (
            "reply:sessionActionApproval",
            call_reply(
                id,
                "sessionActionApproval",
                json!(org),
                json!({ "result": "refused", "reason": { "kind": "approvalNotFound" } }),
            ),
        ),
        other => panic!("unexpected baseline variant index {other}"),
    }
}
