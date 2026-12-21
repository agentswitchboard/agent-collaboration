use super::{EngineAttemptAction, engine_intent_digest};
use central_link_protocol::{
    CentralLinkRpc,
    person_link_rpc::{EngineRepairRpc, OrganizationEngineRepairRequest as Request},
};
use central_person_link::PersonFrame;
use fleet_rpc::Envelope;

const ORGANIZATION: &str = "019f0000-0000-7000-8000-000000000001";
const OPERATION: &str = "019f0000-0000-7000-8000-000000000002";
const ATTEMPT: &str = "019f0000-0000-7000-8000-000000000003";

#[test]
fn engine_repair_digest_binds_action_and_subject_to_the_organization_request() {
    for (action, expected) in [
        (
            EngineAttemptAction::Retry,
            "s9MoPr4AGmf6i8hshrVpS1peSukRBSuyqTHQgJZJupCN3w_qbqAq-kLIvFbdrkouo8oh45NrAKbZ11hu-XhBUw",
        ),
        (
            EngineAttemptAction::Discard,
            "Ix4TnV27s1lag4IZlGxACTEmgNbQDlqRttgcQvaulGQqNkuh6QRCyRRji_3j82YPHWSzuYC-5OonKzgGdlaaBw",
        ),
    ] {
        assert_eq!(
            engine_intent_digest(
                &ORGANIZATION.to_owned().try_into().unwrap(),
                &OPERATION.parse().unwrap(),
                action,
                ATTEMPT.parse().unwrap()
            )
            .unwrap(),
            expected
        );
    }
}

#[test]
fn engine_repair_mutations_alone_take_the_turn_and_no_repair_binds_a_holder() {
    let operation_id: workspace_ids::RequestId = OPERATION.parse().unwrap();
    let attempt_id = ATTEMPT.parse().unwrap();
    for (body, needs_turn) in [
        (Request::Health {}, false),
        (
            Request::ListRetired {
                after: None,
                limit: 1.try_into().unwrap(),
            },
            false,
        ),
        (
            Request::Retry {
                operation_id: operation_id.clone(),
                attempt_id,
            },
            true,
        ),
        (
            Request::Discard {
                operation_id,
                attempt_id,
            },
            true,
        ),
    ] {
        let request = Envelope {
            target: ORGANIZATION.to_owned().try_into().unwrap(),
            body,
        };
        let call = EngineRepairRpc::request(request.clone());
        assert!(!crate::is_approval_holder_call(Some(&call)));
        let frame = PersonFrame::EngineRepair {
            correlation: "019f0000-0000-7000-8000-000000000004".parse().unwrap(),
            request,
        };
        assert_eq!(
            super::super::frame_turns::person_frame_needs_central_turn(&frame),
            needs_turn
        );
    }
}
