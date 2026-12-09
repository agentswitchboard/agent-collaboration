//! The signed-in Owner standing a remote-create grant is minted under
//! (`workspace-collaboration/DEL-04`): live floors, an active manager
//! membership in the fixture workspace, and the machine's first allowance.
use fleet_actor_identity::{CentralCreateGrantAuthority, OwnerCreateWitness};
use fleet_machine_login::AllowanceGeneration;
use workspace_model::workspace_membership::MembershipGeneration;

use super::fixtures::{SessionStoreFixture, WORKSPACE, id, time, workspace};

/// Seeds the Owner's standing and returns the witness a grant would carry.
pub async fn owner_witness(fixture: &SessionStoreFixture) -> CentralCreateGrantAuthority {
    let (organization, owner) = (fixture.organization_id().as_str().to_owned(), id(90));
    for (sql, binds) in [
        (
            "INSERT INTO signin_authorization_floors VALUES (?, 3, 'active', 'policy', 0, 0, 0)",
            vec![organization.as_str()],
        ),
        (
            "INSERT INTO signin_person_authorization_floors VALUES (?, ?, ?, 4, 'active', 0, 0)",
            vec![id(91).as_str(), organization.as_str(), owner.as_str()],
        ),
        (
            "INSERT INTO workspace_members (membership_id, workspace_id, person_id, role, state, \
             membership_generation, added_via, added_by_person_id, removed_at, \
             removed_by_person_id, created_at, updated_at) VALUES (?, ?, ?, \
             'workspace_manager', 'active', 1, 'owner_self_join', ?, NULL, NULL, \
             '1970-01-01T00:00:00.000Z', '1970-01-01T00:00:00.000Z')",
            vec![
                id(92).as_str(),
                workspace(WORKSPACE).as_str(),
                owner.as_str(),
                owner.as_str(),
            ],
        ),
    ] {
        fixture.execute(sql, &binds).await;
    }
    CentralCreateGrantAuthority::Owner(OwnerCreateWitness {
        person_id: owner.parse().unwrap(),
        membership_generation: MembershipGeneration::from_stored(1).unwrap(),
        organization_revision: 3,
        person_revision: 4,
        valid_until_ms: time(61_000).timestamp_millis().try_into().unwrap(),
        allowance_generation: AllowanceGeneration::from_stored(1).unwrap(),
    })
}
