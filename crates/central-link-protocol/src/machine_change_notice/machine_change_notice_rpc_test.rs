use crate::{
    EgressReader, FrameDirection, MacVocabulary, ProtocolError, decode_text, encode_central_egress,
};
use serde_json::{Value, json};

#[test]
fn only_v6_macs_receive_change_calls() {
    let id = "019f0000-0000-7000-8000-00000000d401";
    for topic in [
        json!({"kind":"keepWarmPolicy"}),
        json!({"kind":"keepWarmPolicy","workspaceId":id}),
        json!({"kind":"keepWarmPolicy","sessionId":id}),
        json!({"kind":"sessionApprovalChanged","approvalId":id}),
        json!({"kind":"wakeChanged","wakeId":id}),
        json!({"kind":"sessionControlChanged","sessionId":id}),
    ] {
        let mut wire = json!({"kind":"callMac","correlationId":id,"request":{
            "call":"machineChangeNotice","envelope":{
                "target":{"organizationId":id,"machineId":id,"enrollmentId":id},
                "body":{"topic":topic}
            }
        }});
        let frame = decode_text(&wire.to_string(), FrameDirection::ToRouter).unwrap();
        let (text, _) = encode_central_egress(&frame, EgressReader::Mac(MacVocabulary::new(6)))
            .unwrap()
            .into_parts();
        assert_eq!(serde_json::from_str::<Value>(&text).unwrap(), wire);
        for number in 0..6 {
            assert!(
                matches!(encode_central_egress(&frame,EgressReader::Mac(MacVocabulary::new(number))), Err(ProtocolError::VocabularyTooOld {required:6,reader}) if reader == number)
            );
        }
        wire["request"]["envelope"]["body"]["topic"]["extra"] = json!(true);
        assert!(decode_text(&wire.to_string(), FrameDirection::ToRouter).is_err());
    }
}

#[test]
fn old_welcome_bytes_survive_both_rollout_orders() {
    let legacy = r#"{"kind":"welcome","machineId":"019f0000-0000-7000-8000-00000000d401","centralTime":"2030-01-01T00:00:00Z","effectiveExpiresAt":"2030-01-01T00:10:00Z"}"#;
    let current = legacy.replace('}', r#","centralVocabulary":6}"#);
    for input in [legacy, current.as_str()] {
        let frame = decode_text(input, FrameDirection::ToRouter).unwrap();
        for number in 0..=6 {
            let (text, _) =
                encode_central_egress(&frame, EgressReader::Mac(MacVocabulary::new(number)))
                    .unwrap()
                    .into_parts();
            assert_eq!(text, if number < 6 { legacy } else { input });
        }
    }
}
