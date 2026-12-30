use super::{CommittedMachineChangeNotice, MachineChangeTarget};
use central_link_protocol::MachineChangeTopic;
use fleet_contracts::WakeChange;
use fleet_identity_protocol::{EnrollmentId, OrganizationId};
use workspace_ids::MachineId;

const FIRST: &str = "019f0000-0000-7000-8000-00000000d101";
const SECOND: &str = "019f0000-0000-7000-8000-00000000d102";

#[test]
fn wake_creator_and_recipient_share_one_notice_only_when_on_the_same_machine() {
    let org: OrganizationId = FIRST.to_owned().try_into().unwrap();
    let other: OrganizationId = SECOND.to_owned().try_into().unwrap();
    let creator: MachineId = FIRST.parse().unwrap();
    let recipient: MachineId = SECOND.parse().unwrap();
    let enrollment: EnrollmentId = FIRST.to_owned().try_into().unwrap();
    for (source, count, broadcast) in [
        (Some(creator.clone()), 2, false),
        (Some(recipient.clone()), 1, false),
        (None, 1, true),
    ] {
        let change = WakeChange {
            wake_id: FIRST.parse().unwrap(),
            creator_machine: source.clone(),
            target_machine: recipient.clone(),
        };
        let notices = CommittedMachineChangeNotice::for_wakes(&org, vec![change]);
        assert_eq!(notices.len(), count);
        assert_eq!(
            matches!(
                notices.first().unwrap().target,
                MachineChangeTarget::OrganizationMachines { .. }
            ),
            broadcast
        );
        for (organization, machine, expected) in [
            (
                &org,
                &creator,
                usize::from(source.as_ref() != Some(&recipient)),
            ),
            (&org, &recipient, 1),
            (&other, &recipient, 0),
        ] {
            let calls = notices
                .iter()
                .filter_map(|notice| notice.call_for(organization, machine, &enrollment));
            assert_eq!(calls.count(), expected);
        }
    }
}

#[test]
fn approval_change_cannot_cross_enrollments() {
    let organization_id: OrganizationId = FIRST.to_owned().try_into().unwrap();
    let machine_id: MachineId = FIRST.parse().unwrap();
    let enrollment_id: EnrollmentId = FIRST.to_owned().try_into().unwrap();
    let notice = CommittedMachineChangeNotice {
        target: MachineChangeTarget::Machine {
            organization_id: organization_id.clone(),
            machine_id: machine_id.clone(),
            enrollment_id: Some(enrollment_id.clone()),
        },
        topic: MachineChangeTopic::SessionApprovalChanged {
            approval_id: FIRST.parse().unwrap(),
        },
    };
    assert!(
        notice
            .call_for(&organization_id, &machine_id, &enrollment_id)
            .is_some()
    );
    let replacement = SECOND.to_owned().try_into().unwrap();
    assert!(
        notice
            .call_for(&organization_id, &machine_id, &replacement)
            .is_none()
    );
}
