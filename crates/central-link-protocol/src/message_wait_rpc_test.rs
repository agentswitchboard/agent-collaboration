use crate::{CentralCall, CentralCallReply, LinkCallRefusal};
use fleet_identity_protocol::SessionSecret;
use serde_json::json;

const ID: &str = "019f0000-0000-7000-8000-000000000001";
const AT: &str = "2026-12-25T17:00:00Z";

#[test]
fn wait_batch_is_bounded_and_the_reason_vocabulary_is_closed() {
    let report = json!({"messageId": ID, "reason": "noWayIn", "observedAt": AT});
    let mut call = json!({"call":"reportMessageWaits","envelope":{
        "target": ID, "body":{"reports":vec![report.clone(); 64]}
    }});
    let parsed: CentralCall = serde_json::from_value(call.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), call);
    let reports = call["envelope"]["body"]["reports"].as_array_mut().unwrap();
    reports.push(report);
    assert!(serde_json::from_value::<CentralCall>(call.clone()).is_err());
    call["envelope"]["body"]["reports"] =
        json!([{"messageId":ID,"reason":"unknown","observedAt":AT}]);
    assert!(serde_json::from_value::<CentralCall>(call).is_err());
}

#[test]
fn status_detail_requires_session_proof_and_keeps_the_old_status_closed() {
    let mut request = json!({"call":"messageStatusDetail","envelope":{"target":ID,
        "body":{"sessionId":ID, "input": ID, "secret":SessionSecret::from_bytes(&[7;32])}}});
    let parsed: CentralCall = serde_json::from_value(request.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), request);
    request["envelope"]["body"]
        .as_object_mut()
        .unwrap()
        .remove("secret");
    assert!(serde_json::from_value::<CentralCall>(request).is_err());
    for reason in ["noWayIn", "busy", "notOpen", "waitingForApproval"] {
        let mut reply = json!({"call":"messageStatusDetail","envelope":{"target":ID,
            "body":{"detail":{"cutoff":AT, "wait":{"reason":reason,"observedAt":AT},
                "status":{"kind":"delivered","arrivedAt":AT,"deadlinePassed":false}}}}});
        let parsed: CentralCallReply = serde_json::from_value(reply.clone()).unwrap();
        assert_eq!(serde_json::to_value(parsed).unwrap(), reply);
        reply["envelope"]["body"]["detail"]["status"]["reason"] = json!(reason);
        assert!(serde_json::from_value::<CentralCallReply>(reply).is_err());
    }
    assert_eq!(LinkCallRefusal::UnknownCall.authority_close(), None);
}

#[test]
fn pre_wait_status_frames_still_decode_and_encode_without_new_fields() {
    use crate::{FrameDirection, decode_text, encode_text};

    let request = json!({"kind":"request","request":{
        "correlationId":ID,
        "caller":{"kind":"session","value":{"machineId":ID,"sessionId":"chat"}},
        "sessionProof":{"centralSessionId":ID,"secret":SessionSecret::from_bytes(&[7;32])},
        "payload":{"kind":"workspace","request":{
            "requestId":null,"workspaceId":null,
            "operation":{"kind":"list","query":{"kind":"messageStatus","messageId":ID},
                "cursor":{"order":"oldestFirst","position":null},"limit":1}
        }}
    }});
    let reply = json!({"kind":"reply","correlationId":ID,"result":{
        "kind":"workspace","reply":{"actors":[],"result":{"kind":"done","answer":{
            "kind":"messageStatus","status":{"kind":"delivered","arrivedAt":AT,"deadlinePassed":false}
        }}}
    }});
    for (wire, direction) in [
        (request, FrameDirection::ToCentral),
        (reply, FrameDirection::ToRouter),
    ] {
        let frame = decode_text(&wire.to_string(), direction).unwrap();
        let encoded = encode_text(&frame, direction).unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&encoded).unwrap(),
            wire
        );
    }
}
