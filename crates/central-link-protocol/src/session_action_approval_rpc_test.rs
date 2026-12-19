use super::{
    SessionAdmissionApproved, SessionAdmissionApprovedReply, SessionAdmissionApprovedRpc,
    SessionAdmissionApprovedTarget,
};
use crate::{
    DataFrame, FrameDirection, HandledMacCalls, LinkFrame, MacCall, MacCallAddress, MacCallKind,
    MacCallReply, MacCallSkip, MacCapabilities, MacLinkRpc, SocketMacCallState, TypedCallResult,
    decode_text, encode_text,
};
use fleet_rpc::Envelope;
use serde_json::{Value, json};

const ORGANIZATION: &str = "019f0000-0000-7000-8000-00000000d401";
const MACHINE: &str = "019f0000-0000-7000-8000-00000000d402";
const ENROLLMENT: &str = "019f0000-0000-7000-8000-00000000d403";
const OTHER_ID: &str = "019f0000-0000-7000-8000-00000000d404";
const APPROVAL: &str = "019f0000-0000-7000-8000-00000000d405";
const CORRELATION: &str = "019f0000-0000-7000-8000-00000000d406";

fn admission_target() -> SessionAdmissionApprovedTarget {
    SessionAdmissionApprovedTarget {
        organization_id: ORGANIZATION.to_owned().try_into().unwrap(),
        machine_id: MACHINE.parse().unwrap(),
        enrollment_id: ENROLLMENT.to_owned().try_into().unwrap(),
    }
}

fn admission_call(target: SessionAdmissionApprovedTarget) -> MacCall {
    SessionAdmissionApprovedRpc::request(Envelope {
        target,
        body: SessionAdmissionApproved {
            approval_id: APPROVAL.parse().unwrap(),
        },
    })
}

#[test]
fn admission_push_wire_carries_only_the_exact_enrollment_and_approval_id() {
    let call = LinkFrame::Data(DataFrame::CallMac {
        correlation_id: CORRELATION.parse().unwrap(),
        request: Box::new(admission_call(admission_target())),
    });
    let wire = json!({
        "kind": "callMac",
        "correlationId": CORRELATION,
        "request": {
            "call": "sessionAdmissionApproved",
            "envelope": {
                "target": {
                    "organizationId": ORGANIZATION,
                    "machineId": MACHINE,
                    "enrollmentId": ENROLLMENT
                },
                "body": {"approvalId": APPROVAL}
            }
        }
    });
    let encoded = encode_text(&call, FrameDirection::ToRouter).unwrap();
    assert_eq!(serde_json::from_str::<Value>(&encoded).unwrap(), wire);
    assert_eq!(
        decode_text(&encoded, FrameDirection::ToRouter).unwrap(),
        call
    );
    assert!(decode_text(&encoded, FrameDirection::ToCentral).is_err());

    for invalid_body in [
        json!([APPROVAL]),
        json!({"approvalId": APPROVAL, "extra": true}),
    ] {
        let mut invalid = wire.clone();
        invalid["request"]["envelope"]["body"] = invalid_body;
        assert!(decode_text(&invalid.to_string(), FrameDirection::ToRouter).is_err());
    }
}

#[test]
fn admission_push_requires_its_capability_and_exact_enrollment_on_the_reply() {
    let target = admission_target();
    let call = admission_call(target.clone());
    let mut socket = SocketMacCallState::default();
    assert_eq!(
        call.announceable_kind(),
        Some(MacCallKind::SessionAdmissionApproved)
    );
    assert_eq!(
        socket.check_request(&call),
        Err(MacCallSkip::KindNotAdvertised)
    );
    socket
        .announce(MacCapabilities {
            handled_calls: HandledMacCalls::try_from(vec![MacCallKind::SessionAdmissionApproved])
                .unwrap(),
        })
        .unwrap();
    assert_eq!(socket.check_request(&call), Ok(()));

    let address = MacCallAddress::from(&call);
    assert!(address.permits(
        &target.organization_id,
        &target.machine_id,
        &target.enrollment_id,
        None
    ));
    let other_enrollment = OTHER_ID.to_owned().try_into().unwrap();
    assert!(!address.permits(
        &target.organization_id,
        &target.machine_id,
        &other_enrollment,
        None
    ));

    let reply = |target| TypedCallResult::Answered {
        reply: MacCallReply::session_admission_approved(
            target,
            SessionAdmissionApprovedReply::Received {},
        ),
    };
    assert!(address.matches_reply(&reply(target.clone())));
    assert!(
        !address.matches_reply(&reply(SessionAdmissionApprovedTarget {
            enrollment_id: other_enrollment,
            ..target
        }))
    );
}
