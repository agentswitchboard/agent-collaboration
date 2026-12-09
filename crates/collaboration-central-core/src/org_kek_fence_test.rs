use super::{OrgStoreRotationWitness, check_rotation_completion};
use fleet_identity_protocol::OrganizationId;

fn org(suffix: &str) -> OrganizationId {
    serde_json::from_str(&format!("\"0195c1e0-0000-7000-8000-0000000000{suffix}\""))
        .expect("valid org id")
}

#[test]
fn completion_check_requires_ledger_floor_and_every_store_witness() {
    let org_a = org("01");
    let org_b = org("02");
    let org_c = org("03");

    let all_done = vec![
        OrgStoreRotationWitness {
            organization_id: org_a.clone(),
            floor_installed: 2,
            old_rows: 0,
            needs_resweep: false,
        },
        OrgStoreRotationWitness {
            organization_id: org_b.clone(),
            floor_installed: 2,
            old_rows: 0,
            needs_resweep: false,
        },
    ];
    let report = check_rotation_completion(2, 2, &all_done);
    assert!(report.complete);
    assert!(report.incomplete_organizations.is_empty());

    // Ledger floor behind target -> incomplete even if stores look done.
    let low_ledger = check_rotation_completion(1, 2, &all_done);
    assert!(!low_ledger.complete);

    // Cold/restored/un-swept stores fail completion.
    let mixed = vec![
        OrgStoreRotationWitness {
            organization_id: org_a.clone(),
            floor_installed: 1,
            old_rows: 0,
            needs_resweep: false,
        },
        OrgStoreRotationWitness {
            organization_id: org_b.clone(),
            floor_installed: 2,
            old_rows: 1,
            needs_resweep: false,
        },
        OrgStoreRotationWitness {
            organization_id: org_c.clone(),
            floor_installed: 2,
            old_rows: 0,
            needs_resweep: true,
        },
    ];
    let bad_report = check_rotation_completion(2, 2, &mixed);
    assert!(!bad_report.complete);
    assert_eq!(
        bad_report.incomplete_organizations,
        vec![org_a, org_b, org_c]
    );
}
