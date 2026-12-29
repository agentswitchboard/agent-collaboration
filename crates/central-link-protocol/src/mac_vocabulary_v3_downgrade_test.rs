use super::samples::{SampleIds, call_reply, decode_frame};
use crate::LinkFrame;
use serde_json::json;

pub(super) const NEVER_SENT_BELOW_VOCABULARY: [&str; 7] = [
    "callMac:createSession", // baseline sample 15 starts Codex
    "callMac:ordinary",
    "callMac:controlSession",
    "callMac:promptSession",
    "callMac:stagePromptPart",
    "callMac:readPromptPart",
    "callMac:deliverRemotePromptOutcome",
];

pub(super) fn sample(ids: &SampleIds, variant: usize) -> (&'static str, LinkFrame) {
    let SampleIds {
        id,
        org,
        machine,
        other,
        ..
    } = ids;
    let mac = |call, body| {
        decode_frame(json!({
            "kind":"callMac","correlationId":id,"request":{"call":call,"envelope":{
                "target":{"organizationId":org,"machineId":machine,"enrollmentId":other},
                "body":body
            }}
        }))
    };
    let reply = |call, body| call_reply(id, call, json!(org), body);
    let refused = json!({"result":"refused","reason":{"kind":"notAuthorized"}});
    let create = |creator| {
        mac(
            "createSession",
            json!({
                "operationId":id, "grant":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
                "workspaceId":other,"agentProgram":"claude","workingDirectory":"/tmp/work",
                "access":"workspaceWrite","mode":"plan","creator":creator
            }),
        )
    };
    match variant {
        59 => (
            "callMac:ordinary",
            create(json!({"kind":"ordinarySessionCreator","creatorCentralSessionId":id})),
        ),
        60 => (
            "callMac:controlSession",
            mac("controlSession", json!({"scope":{"kind":"fullSync"}})),
        ),
        61 => (
            "callMac:promptSession",
            mac(
                "promptSession",
                json!({
                    "operationId":id,"callerCentralSessionId":other,"targetSessionId":"agent",
                    "targetStanding":"active","payload":{"kind":"inline","text":"hello"},"delivery":"auto"
                }),
            ),
        ),
        62 => (
            "callMac:stagePromptPart",
            mac(
                "stagePromptPart",
                json!({
                    "operationId":id,"callerCentralSessionId":other,"offset":0,"chunk":"a",
                    "totalBytes":200000,"sha512":"0".repeat(128)
                }),
            ),
        ),
        63 => (
            "callMac:readPromptPart",
            mac(
                "readPromptPart",
                json!({
                    "operationId":id,"callerCentralSessionId":other,"offset":1
                }),
            ),
        ),
        64 => (
            "callMac:deliverRemotePromptOutcome",
            mac(
                "deliverRemotePromptOutcome",
                json!({
                    "operationId":id,"target":{"machineId":machine,"sessionId":"agent"},
                    "outcome":{"result":"outputUnavailable","reason":"hostRestarted"}
                }),
            ),
        ),
        65 => (
            "reply:listWorkspaceSessions",
            reply("listWorkspaceSessions", refused),
        ),
        66 => (
            "reply:controlRemoteSession",
            reply("controlRemoteSession", refused),
        ),
        67 => (
            "reply:readMachineSessionControlState",
            reply(
                "readMachineSessionControlState",
                json!({"states":[{"centralSessionId":id,"state":{"kind":"unreadable"}}]}),
            ),
        ),
        68 => (
            "reply:stageRemotePromptPart",
            reply("stageRemotePromptPart", refused),
        ),
        69 => (
            "reply:promptRemoteSession",
            reply("promptRemoteSession", refused),
        ),
        70 => (
            "reply:readRemotePromptPart",
            reply("readRemotePromptPart", refused),
        ),
        71 => (
            "reply:reportRemotePromptOutcome",
            reply(
                "reportRemotePromptOutcome",
                json!({"result":"callerNotReached"}),
            ),
        ),
        72 => (
            "downgrade:update",
            reply(
                "createSession",
                json!({"result":"refused","reason":{"kind":"machineRequiresUpdate","machineLabel":"target"}}),
            ),
        ),
        73 => (
            "callMac:legacyDelegate",
            create(json!({"kind":"parentSession","parentCentralSessionId":id})),
        ),
        _ => panic!("unknown V3 sample {variant}"),
    }
}
