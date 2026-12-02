//! The destination chain's own contract (guard map G48). The reducer only lets the current
//! parent pass a request on, so the chain's check of who is passing it on is reached here.
use fleet_identity_protocol::EnrollmentId;

use crate::approval_lifecycle_values::ApprovalDestinations;
use crate::{ApprovalEnrollment, ApprovalRouteDestination, ApprovalSession};

fn chain_session(number: u16) -> ApprovalSession {
    ApprovalSession {
        enrollment: ApprovalEnrollment {
            machine_id: format!("019ac19f-aa00-7000-8000-00000000{:04x}", 0x7001)
                .parse()
                .unwrap(),
            enrollment_id: EnrollmentId::try_from(format!(
                "019ac19f-aa00-7000-8000-00000000{:04x}",
                0x7002
            ))
            .unwrap(),
        },
        session_id: format!("019ac19f-aa00-7000-8000-00000000{number:04x}")
            .parse()
            .unwrap(),
    }
}

#[test]
fn only_the_current_parent_can_extend_the_destination_chain() {
    // Arrange
    let current = chain_session(0x7010);
    let earlier = chain_session(0x7011);
    let chain = ApprovalDestinations::Session {
        previous: vec![earlier.clone()],
        current,
    };

    // Act
    let extended = chain.add(&earlier, &ApprovalRouteDestination::People);

    // Assert
    assert_eq!(
        extended, None,
        "a session other than the current parent extended the destination chain"
    );
}
