use super::{
    ApprovalHolderTarget, ApprovalServiceTarget, DecideApprovalRpc, DecideReply, DecideRequest,
    DeliverEndingReply, DeliverEndingRequest, DeliverEndingRpc, PassOnApprovalRpc, PassOnReply,
    PassOnRequest, Raise, RaiseApprovalRpc, RaiseReply, RegisterRunReply, RegisterRunRequest,
    RegisterRunRpc, Rpc, StopApprovalRpc, StopReply, StopRequest,
};
use serde_json::json;

#[test]
fn the_approval_table_has_six_typed_bindings_in_the_two_directions() {
    fn bound<
        Call: Rpc<Target = Target, Request = Request, Reply = Reply>,
        Target,
        Request,
        Reply,
    >() {
    }

    bound::<RegisterRunRpc, ApprovalServiceTarget, RegisterRunRequest, RegisterRunReply>();
    bound::<RaiseApprovalRpc, ApprovalServiceTarget, Raise, RaiseReply>();
    bound::<StopApprovalRpc, ApprovalServiceTarget, StopRequest, StopReply>();
    bound::<DeliverEndingRpc, ApprovalHolderTarget, DeliverEndingRequest, DeliverEndingReply>();
    bound::<DecideApprovalRpc, ApprovalServiceTarget, DecideRequest, DecideReply>();
    bound::<PassOnApprovalRpc, ApprovalServiceTarget, PassOnRequest, PassOnReply>();
}

#[test]
fn approval_targets_are_named_and_the_service_target_has_no_holder_claims() {
    let organization = "01934a50-1000-7000-8000-000000000001";
    let machine = "01934a50-1000-7000-8000-000000000002";
    let enrollment = "01934a50-1000-7000-8000-000000000003";
    let run = "01934a50-1000-7000-8000-000000000004";

    let central = json!({"organizationId": organization});
    let decoded: ApprovalServiceTarget = serde_json::from_value(central.clone()).unwrap();
    assert_eq!(serde_json::to_value(decoded).unwrap(), central);
    assert!(serde_json::from_value::<ApprovalServiceTarget>(json!([organization])).is_err());
    assert!(
        serde_json::from_value::<ApprovalServiceTarget>(json!({
            "organizationId": organization, "machineId": machine
        }))
        .is_err()
    );

    let holder = json!({
        "organizationId": organization, "machineId": machine, "enrollmentId": enrollment,
        "routerRun": run
    });
    let decoded: ApprovalHolderTarget = serde_json::from_value(holder.clone()).unwrap();
    assert_eq!(serde_json::to_value(decoded).unwrap(), holder);
    assert!(
        serde_json::from_value::<ApprovalHolderTarget>(json!([
            organization,
            machine,
            enrollment,
            run
        ]))
        .is_err()
    );
}

#[test]
fn register_run_request_and_reply_envelopes_use_named_fields() {
    use fleet_rpc::Envelope;
    use serde::{Serialize, de::DeserializeOwned};

    fn check_envelope<Body: DeserializeOwned + Serialize>(body: serde_json::Value) {
        let target = json!({"organizationId":"01934a50-1000-7000-8000-000000000001"});
        let named = json!({"target":target,"body":body});
        let decoded: Envelope<ApprovalServiceTarget, Body> =
            serde_json::from_value(named.clone()).unwrap();
        assert_eq!(serde_json::to_value(decoded).unwrap(), named);
        for invalid in [
            json!([target, body]),
            json!({"target":target,"body":body,"correlation":"not an envelope field"}),
            json!({"target":target}),
        ] {
            assert!(
                serde_json::from_value::<Envelope<ApprovalServiceTarget, Body>>(invalid).is_err()
            );
        }
    }

    check_envelope::<RegisterRunRequest>(
        json!({"routerRun":"01934a50-1000-7000-8000-000000000004"}),
    );
    check_envelope::<RegisterRunReply>(json!({"kind":"registered"}));
}

#[test]
fn mac_calls_classify_announceable_kinds_check_mac_and_run_and_build_matching_replies() {
    use crate::{
        MacCall, MacCallAddress, MacCallKind, MacCallReply, TypedCallResult,
        approval_rpc::{ApprovalNotice, ApprovalNoticeReply, ApprovalNoticeTarget},
        test_calls::ProbeRequest,
    };
    use fleet_rpc::Envelope;

    let organization: fleet_identity_protocol::OrganizationId =
        serde_json::from_value(json!("01934a50-1000-7000-8000-000000000001")).unwrap();
    let machine: workspace_ids::MachineId = "01934a50-1000-7000-8000-000000000002".parse().unwrap();
    let other_machine: workspace_ids::MachineId =
        "01934a50-1000-7000-8000-000000000099".parse().unwrap();
    let enrollment: fleet_identity_protocol::EnrollmentId =
        serde_json::from_value(json!("01934a50-1000-7000-8000-000000000003")).unwrap();
    let run: approval_request_protocol::RouterRunId =
        "01934a50-1000-7000-8000-000000000004".parse().unwrap();
    let other_run: approval_request_protocol::RouterRunId =
        "01934a50-1000-7000-8000-000000000005".parse().unwrap();

    let ending_target = ApprovalHolderTarget {
        organization_id: organization.clone(),
        machine_id: machine.clone(),
        enrollment_id: enrollment.clone(),
        router_run: run.clone(),
    };
    let ending_body: DeliverEndingRequest = serde_json::from_value(json!({
        "requestId": "01934a50-1000-7000-8000-000000000010",
        "contentsDigest": "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        "ending": {"kind": "providerApproval", "ending": {"kind": "timedOut"}}
    }))
    .unwrap();
    let ending_call = MacCall::DeliverEnding(Envelope {
        target: ending_target.clone(),
        body: ending_body,
    });
    assert_eq!(
        ending_call.announceable_kind(),
        Some(MacCallKind::DeliverEnding)
    );
    let ending_address = MacCallAddress::from(&ending_call);
    assert!(ending_address.matches_mac_and_run(&machine, &run));
    assert!(!ending_address.matches_mac_and_run(&other_machine, &run));
    assert!(!ending_address.matches_mac_and_run(&machine, &other_run));
    let ending_reply = MacCallReply::deliver_ending(ending_target, DeliverEndingReply::Received {});
    assert!(ending_address.matches_reply(&TypedCallResult::Answered {
        reply: ending_reply,
    }));

    let notice_target = ApprovalNoticeTarget {
        organization_id: organization,
        machine_id: machine.clone(),
        enrollment_id: enrollment,
        session_id: "01934a50-1000-7000-8000-000000000011".parse().unwrap(),
    };
    let notice_call = MacCall::ApprovalNotice(Envelope {
        target: notice_target.clone(),
        body: ApprovalNotice {
            request_id: "01934a50-1000-7000-8000-000000000012".parse().unwrap(),
        },
    });
    assert_eq!(
        notice_call.announceable_kind(),
        Some(MacCallKind::ApprovalNotice)
    );
    let notice_address = MacCallAddress::from(&notice_call);
    assert!(notice_address.matches_mac_and_run(&machine, &run));
    assert!(notice_address.matches_mac_and_run(&machine, &other_run));
    assert!(!notice_address.matches_mac_and_run(&other_machine, &run));
    let notice_reply =
        MacCallReply::approval_notice(notice_target, ApprovalNoticeReply::Received {});
    assert!(notice_address.matches_reply(&TypedCallResult::Answered {
        reply: notice_reply,
    }));

    let probe_call = MacCall::MacProbe(Envelope {
        target: machine,
        body: ProbeRequest { sequence: 1 },
    });
    assert_eq!(probe_call.announceable_kind(), None);
}
