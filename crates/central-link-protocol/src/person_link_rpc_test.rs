use crate::{FrameDirection, ProtocolError, decode_text};
use serde_json::{Value, json};

const ORGANIZATION: &str = "019f0000-0000-7000-8000-00000000d201";
const WORKSPACE: &str = "019f0000-0000-7000-8000-00000000d202";
const CORRELATION: &str = "019f0000-0000-7000-8000-00000000d203";

#[test]
fn workspace_lookup_codec_rejects_positional_body_decoder() {
    assert_named_body(
        "lookupOrganizationWorkspace",
        json!({"workspaceId":WORKSPACE}),
        json!([WORKSPACE]),
    );
}

#[test]
fn change_records_codec_rejects_positional_body_decoder() {
    assert_named_body(
        "readOrganizationChangeRecords",
        json!({"after":null,"limit":1}),
        json!([null, 1]),
    );
}

fn assert_named_body(call: &str, named: Value, positional: Value) {
    let frame = |body: Value| {
        json!({
            "kind":"callCentral", "correlationId":CORRELATION,
            "request":{"call":call,"envelope":{"target":ORGANIZATION,"body":body}},
        })
        .to_string()
    };
    assert!(decode_text(&frame(named), FrameDirection::ToCentral).is_ok());
    let decoded = decode_text(&frame(positional), FrameDirection::ToCentral);
    assert!(
        matches!(decoded, Err(ProtocolError::Json(_))),
        "{call}: positional body must be rejected as invalid JSON, got {decoded:?}",
    );
}

#[test]
fn machine_revocation_codec_rejects_positional_body_decoder() {
    assert_named_body(
        "revokeOrganizationMachineEnrollment",
        json!({"operationId":CORRELATION,"enrollmentId":WORKSPACE}),
        json!([CORRELATION, WORKSPACE]),
    );
}

#[test]
fn machine_revocation_wire_names_each_answer_and_refuses_unknown_fields() {
    use super::{
        RevokeOrganizationMachineEnrollment, RevokeOrganizationMachineEnrollmentRefusal as Refusal,
        RevokeOrganizationMachineEnrollmentResult as Answer,
    };
    let within_seconds = std::num::NonZeroU32::new(900).unwrap();
    for (answer, wire) in [
        (Answer::Revoked {}, json!({"result":"revoked"})),
        (Answer::NotFound {}, json!({"result":"notFound"})),
        (Answer::AlreadyEnded {}, json!({"result":"alreadyEnded"})),
        (
            Answer::Refused {
                reason: Refusal::NotPermitted {},
            },
            json!({"result":"refused","reason":{"kind":"notPermitted"}}),
        ),
        (
            Answer::Refused {
                reason: Refusal::SecondFactorRequired { within_seconds },
            },
            json!({"result":"refused","reason":{"kind":"secondFactorRequired","withinSeconds":900}}),
        ),
    ] {
        assert_eq!(serde_json::to_value(answer).unwrap(), wire);
        assert_eq!(serde_json::from_value::<Answer>(wire).unwrap(), answer);
    }
    let extra = json!({"operationId":CORRELATION,"enrollmentId":WORKSPACE,"actor":ORGANIZATION});
    assert!(serde_json::from_value::<RevokeOrganizationMachineEnrollment>(extra).is_err());
}
