//! Bridges the Tokio Central fixture's grants to the enrolled fixture Mac. The Central side
//! lives with `MachineLinkFixture` and the Mac side with the message system's test support;
//! this module only converts between their identifier types.
use std::sync::Arc;

use collaboration_central_tokio::test_support::MachineLinkFixture;
use switchboard_central_link::DialAddress;
use switchboard_machine_enrollment::{EnrollmentId, MachineId, SecretValue};
use switchboard_message_custody::{
    handover_notice::ManagedNoticePort, recipient_sessions::RecipientSessionDirectory,
};
use switchboard_message_system::test_support::{EnrolledFixtureMac, RunningFixtureMac};
use workspace_ids::{RequestId, SessionRef};

pub(super) async fn grant_at_central(
    central: &MachineLinkFixture,
    machine_id: &MachineId,
    approval_request: RequestId,
) -> (EnrollmentId, SecretValue) {
    let enrollment = approve_at_central(central, machine_id, approval_request).await;
    let token = grant_for_enrollment(central, machine_id, enrollment).await;
    (enrollment, token)
}

pub(super) async fn approve_at_central(
    central: &MachineLinkFixture,
    machine_id: &MachineId,
    approval_request: RequestId,
) -> EnrollmentId {
    central
        .approve_machine(machine_id.as_str(), &approval_request.to_string())
        .await
        .unwrap()
        .parse()
        .unwrap()
}

pub(super) async fn grant_for_enrollment(
    central: &MachineLinkFixture,
    machine_id: &MachineId,
    enrollment: EnrollmentId,
) -> SecretValue {
    let token = central
        .grant_machine_token(machine_id.as_str(), &enrollment.to_string())
        .await
        .unwrap();
    SecretValue::new(token).unwrap()
}

/// A fixture Mac under the Central fixture's root, enrolled through its grants.
pub(super) async fn enroll_mac(
    central: &MachineLinkFixture,
    name: &str,
    approval_request: RequestId,
) -> EnrolledFixtureMac {
    EnrolledFixtureMac::enroll(
        central.root_path(),
        name,
        central.clock.clone(),
        central.organization_id.as_str().parse().unwrap(),
        move |machine_id| async move {
            grant_at_central(central, &machine_id, approval_request).await
        },
    )
    .await
}

/// Starts `mac` against the Central fixture's link on the fixture's clock.
pub(super) async fn start_mac(
    mac: &EnrolledFixtureMac,
    central: &MachineLinkFixture,
    recipients: Arc<dyn RecipientSessionDirectory>,
    notice: Option<Arc<dyn ManagedNoticePort>>,
    additional_sessions: &[SessionRef],
) -> RunningFixtureMac {
    let link = central
        .url(central.organization_id.as_str())
        .replacen("http://", "ws://", 1);
    let addresses = std::iter::once(mac.address.clone())
        .chain(additional_sessions.iter().cloned())
        .collect::<Vec<_>>();
    let proof =
        crate::registered_session_fixture::fixture_custody_proofs(central, &addresses).await;
    mac.start_with_events(
        DialAddress::test_loopback(&link).unwrap(),
        central.clock.clone(),
        recipients,
        move |events| {
            let events = events.with_request_session_proofs(proof);
            match notice {
                Some(notice) => events.with_managed_notice(move |_| notice.clone()),
                None => events,
            }
        },
    )
    .await
}
