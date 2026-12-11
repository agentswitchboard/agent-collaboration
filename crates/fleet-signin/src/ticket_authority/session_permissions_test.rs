use std::collections::BTreeSet;

use switchboard_session_ports::WorkspaceSessionPermission::{DriveSessions, ReadSessions};
use workspace_capability_ticket::WorkspacePermissions;

use super::{
    AwsLcVerifier, ISSUED, NOW_MS, PERSON_A, ready_feed, router, signed_ticket_granting,
    verify_ticket_signature,
};

/// D43, R58: a read grant admits reading its workspace's sessions only; a grant that also
/// carries write admits driving them too. Every admitted workspace gets the same pair.
#[test]
fn a_read_grant_reads_only_and_a_read_write_grant_also_drives() {
    let feed = ready_feed(ISSUED);
    let session_permissions = |permissions| {
        let token = signed_ticket_granting(PERSON_A, ISSUED, permissions);
        let pending = feed
            .prepare_admission(&router(), token.as_bytes(), NOW_MS)
            .unwrap();
        let verified =
            futures_util::FutureExt::now_or_never(verify_ticket_signature(pending, &AwsLcVerifier))
                .unwrap()
                .unwrap();
        let admitted = feed.complete_admission(&verified).unwrap().principal;
        let ticket = admitted.workspace_ticket().unwrap();
        ticket
            .grants()
            .iter()
            .map(|grant| grant.permissions.clone())
            .collect::<Vec<_>>()
    };
    let reads = BTreeSet::from([ReadSessions]);
    let drives = BTreeSet::from([ReadSessions, DriveSessions]);
    assert_eq!(
        session_permissions(WorkspacePermissions::Read),
        vec![reads; 2]
    );
    assert_eq!(
        session_permissions(WorkspacePermissions::ReadWrite),
        vec![drives; 2]
    );
}
