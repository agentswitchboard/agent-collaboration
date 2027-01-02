//! Lease frames generated for the same Mac reader matrix as earlier vocabulary additions.
use super::samples::{SampleIds, call_reply, mac_call};
use crate::LinkFrame;
use serde_json::json;

pub(super) fn sample(ids: &SampleIds, variant: usize) -> (&'static str, LinkFrame) {
    let SampleIds {
        id,
        org,
        machine,
        other,
        ts,
    } = ids;
    let holder =
        json!({"organizationId":org,"machineId":machine,"enrollmentId":other,"routerRun":id});
    let service = json!({"organizationId":org});
    let by = json!({"kind":"approvalLease","approvalGrantLeaseId":other,"issuerPersonId":id,
        "targetKind":if variant == 120 { "workspaceRoot" } else { "topSession" }});
    let refused = json!({"kind":"authorityRefused","refusal":{"kind":"runRetired"}});
    match variant {
        110 => (
            "lease:activate",
            mac_call(
                id,
                "activateApprovalLease",
                holder,
                json!({
                    "approvalGrantLeaseId":other,"routerRun":id,"remainingMs":1000,"hardExpiresAt":ts
                }),
            ),
        ),
        111 => (
            "lease:clear",
            mac_call(
                id,
                "clearApprovalLease",
                holder,
                json!({"approvalGrantLeaseId":other,"routerRun":id}),
            ),
        ),
        112 => (
            "lease:ending",
            mac_call(
                id,
                "deliverEnding",
                holder,
                json!({
                    "requestId":id, "contentsDigest":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
                    "ending":{"kind":"providerApproval","ending":{"kind":"decided","answer":1,"by":by}}
                }),
            ),
        ),
        113 => (
            "lease:armed",
            call_reply(
                id,
                "activateApprovalLeaseAck",
                service,
                json!({"kind":"armed"}),
            ),
        ),
        114 => (
            "lease:ackEnded",
            call_reply(
                id,
                "activateApprovalLeaseAck",
                service,
                json!({"kind":"alreadyEnded"}),
            ),
        ),
        115 => (
            "lease:ackRefused",
            call_reply(id, "activateApprovalLeaseAck", service, refused),
        ),
        116 => (
            "lease:expired",
            call_reply(
                id,
                "expireApprovalLease",
                service,
                json!({"kind":"expired"}),
            ),
        ),
        117 => (
            "lease:wrongRun",
            call_reply(
                id,
                "expireApprovalLease",
                service,
                json!({"kind":"wrongRun"}),
            ),
        ),
        118 => (
            "lease:expireRefused",
            call_reply(id, "expireApprovalLease", service, refused),
        ),
        119 => (
            "lease:expiryEnded",
            call_reply(
                id,
                "expireApprovalLease",
                service,
                json!({"kind":"alreadyEnded"}),
            ),
        ),
        120 => (
            "lease:passed",
            call_reply(
                id,
                "passOnApproval",
                service,
                json!({"kind":"passedOnAndDecided","to":{"kind":"people"},"by":by,"at":ts}),
            ),
        ),
        121 => (
            "lease:passReplay",
            call_reply(
                id,
                "passOnApproval",
                service,
                json!({"kind":"alreadyDecided","by":by,"at":ts}),
            ),
        ),
        122 => (
            "lease:decision",
            call_reply(
                id,
                "decideApprovalAsSession",
                service,
                json!({"kind":"alreadyDecided","by":by,"at":ts}),
            ),
        ),
        123 => (
            "lease:read",
            call_reply(
                id,
                "readApprovalForSession",
                service,
                json!({"kind":"request","view":{
                    "kind":"providerApproval","requestId":id,"sessionId":other,
                    "offer":{"title":"Run","description":null,"subject":null,"options":[{"id":1,"label":"Allow","effect":"allow","lasts":{"kind":"thisRequest"}}]},
                    "state":{"kind":"ended","ending":{"kind":"standing","ending":{"kind":"decided","by":by}},
                        "endedAt":"2030-01-01T00:02:00Z","delivery":{"kind":"owed"}},
                    "window":{"raisedAt":"2030-01-01T00:00:00Z","deadline":"2030-01-01T01:00:00Z"}
                }}),
            ),
        ),
        _ => panic!("unknown v7 sample {variant}"),
    }
}
