//! The Mac reports an approval's standing from Central's record alone: an
//! approved approval that was used is `used`, never `approved`, so a waiting
//! operator never acts on a spent approval.
use super::{SessionApprovalAction, SessionApprovalStanding, SessionApprovalSummary};
use central_link_protocol::person_link_rpc::{JoinRequestResolution, JoinRequestState};
use central_link_protocol::person_link_rpc::{SessionActionApprovalRecord, SessionApprovalSubject};
use fleet_identity_protocol::HarnessKind;

const AT: &str = "2030-03-17T17:46:40.000Z";
const LATER: &str = "2030-03-17T18:01:40.000Z";
const OWNER: &str = "019f0000-0000-7000-8000-00000000b0f1";

fn record(
    state: JoinRequestState,
    resolution: Option<JoinRequestResolution>,
    used: bool,
) -> SessionActionApprovalRecord {
    let decided = matches!(
        state,
        JoinRequestState::Approved | JoinRequestState::Declined
    );
    SessionActionApprovalRecord {
        approval_id: "019f0000-0000-7000-8000-00000000b0f2".parse().unwrap(),
        workspace_id: "019f0000-0000-7000-8000-00000000b0f3".parse().unwrap(),
        workspace_name: "Design".to_owned().try_into().unwrap(),
        machine_id: "019f0000-0000-7000-8000-00000000b0f4".parse().unwrap(),
        enrollment_id: "019f0000-0000-7000-8000-00000000b0f5"
            .to_owned()
            .try_into()
            .unwrap(),
        owner_person_id: OWNER.parse().unwrap(),
        subject: SessionApprovalSubject::SessionAdmission {
            agent_session_id: "chat-1".parse().unwrap(),
            harness: HarnessKind::Claude,
        },
        state,
        resolution_reason: resolution,
        decided_by_person_id: decided.then(|| OWNER.parse().unwrap()),
        decided_at: decided.then(|| AT.parse().unwrap()),
        consumed_at: used.then(|| AT.parse().unwrap()),
        expires_at: LATER.parse().unwrap(),
        created_at: AT.parse().unwrap(),
        updated_at: AT.parse().unwrap(),
    }
}

#[test]
fn each_record_state_reports_its_standing_and_only_pending_is_unsettled() {
    use JoinRequestResolution as Reason;
    use JoinRequestState as State;
    let cases = [
        (
            record(State::Pending, None, false),
            SessionApprovalStanding::Pending,
        ),
        (
            record(State::Approved, Some(Reason::ManagerApproved), false),
            SessionApprovalStanding::Approved,
        ),
        (
            record(State::Approved, Some(Reason::ManagerApproved), true),
            SessionApprovalStanding::Used,
        ),
        (
            record(State::Declined, Some(Reason::ManagerDeclined), false),
            SessionApprovalStanding::Declined,
        ),
        (
            record(State::Withdrawn, Some(Reason::RequesterWithdrew), false),
            SessionApprovalStanding::Withdrawn,
        ),
        (
            record(State::Expired, Some(Reason::Expired), false),
            SessionApprovalStanding::Expired,
        ),
    ];
    for (record, standing) in cases {
        let summary = SessionApprovalSummary::from(&record);
        assert_eq!(summary.standing, standing, "{:?}", record.state);
        assert_eq!(
            summary.standing.is_settled(),
            standing != SessionApprovalStanding::Pending
        );
        assert_eq!(summary.action, SessionApprovalAction::SessionAdmission);
        assert_eq!(summary.expires_at, LATER);
    }
}
