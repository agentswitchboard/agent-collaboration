use super::*;
use fleet_identity_protocol::{
    CheckSessionStartEligibility, HarnessKind, RemoteSessionAccess, SessionStartEligibility,
    SessionStartExecution, StartAuthority,
};

#[test]
fn d136_eligibility_cannot_move_between_proposals() {
    let original = CheckSessionStartEligibility {
        execution: SessionStartExecution::new(
            "019f0000-0000-7000-8000-00000000a705".into(),
            "plan".into(),
            RemoteSessionAccess::WriteRestricted,
        )
        .unwrap(),
        workspace_id: "019f0000-0000-7000-8000-00000000a706".parse().unwrap(),
        agent_program: HarnessKind::Claude,
        authority: StartAuthority::RouterOperator {},
    };
    let answer = SessionStartEligibility::Eligible {
        workspace_id: original.workspace_id.clone(),
        binding: original.binding().unwrap(),
    };
    let mut wire = serde_json::to_value(&answer).unwrap();
    assert_eq!(wire["binding"].as_array().map(Vec::len), Some(64));
    assert_eq!(
        serde_json::from_value::<SessionStartEligibility>(wire.clone()).unwrap(),
        answer
    );
    for length in [32, 63, 65] {
        wire["binding"] = serde_json::json!(vec![0_u8; length]);
        assert!(serde_json::from_value::<SessionStartEligibility>(wire.clone()).is_err());
    }
    let accepts = |request: &CheckSessionStartEligibility| {
        CheckSessionStartEligibilityRpc::check_reply(
            CheckSessionStartEligibilityRpc::reply_context(request),
            answer.clone(),
        )
    };
    assert_eq!(accepts(&original).unwrap(), answer);
    for change in 0..6 {
        let mut altered = original.clone();
        match change {
            0 => altered.execution.mode = "auto".to_owned().try_into().unwrap(),
            1 => altered.execution.access = RemoteSessionAccess::WorkspaceWrite,
            2 => {
                altered.execution.operation_id = "019f0000-0000-7000-8000-00000000a707"
                    .to_owned()
                    .try_into()
                    .unwrap()
            }
            3 => altered.workspace_id = "019f0000-0000-7000-8000-00000000a708".parse().unwrap(),
            4 => altered.agent_program = HarnessKind::Cursor,
            _ => {
                altered.authority = StartAuthority::OwnerGrant {
                    grant: fleet_identity_protocol::SessionCreateGrant::from_bytes(&[7; 32]),
                    person_id: "019f0000-0000-7000-8000-00000000a709".parse().unwrap(),
                }
            }
        }
        assert!(matches!(
            accepts(&altered),
            Err(SessionReplyMismatch::StartBinding)
        ));
    }
}
