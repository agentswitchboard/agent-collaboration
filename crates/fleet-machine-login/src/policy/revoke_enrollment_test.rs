use super::super::{
    Decided, EnrollmentFacts, MachineState, StoredEnrollmentState,
    policy_fixture::{
        CountingIds, NOW_MS, NOW_S, active_workspaces, allowance_records, approved, assert_refused,
        decide_token, empty_facts, enrolled, facts, id, person, project, records, time,
    },
};
use super::revoke_machine_enrollment;
use fleet_contracts::{
    EndedMachineClient, EnrollmentRevocationReason, MachineTokenRefusal, RevocationAuditKey,
};
use fleet_signin::organization_change::OrganizationChangeOrigin as Origin;

#[test]
fn owner_revocation_fences_pending_approvals_and_aba_without_a_public_route() {
    let active = enrolled(40, 0, NOW_S);
    let facts = facts(active.clone(), Some(active), 1);
    let operation = RevocationAuditKey::SignedRequest(id(90).try_into().unwrap()).originating();
    let plan = revoke_machine_enrollment(
        &facts,
        &person(),
        &operation,
        "machine:revoke",
        time(NOW_MS),
        &CountingIds::new(),
    )
    .unwrap();
    assert_eq!(
        plan.answer,
        Some(EndedMachineClient {
            enrollment_id: id(40).try_into().unwrap(),
            client_id: id(40).try_into().unwrap()
        })
    );
    let next = project(&facts, &plan);
    assert_eq!(next.machine.as_ref().unwrap().generation.get(), 2);
    assert_eq!(next.machine.as_ref().unwrap().state, MachineState::Revoked);
    assert!(active_workspaces(&next).is_empty());
    assert_eq!(
        next.enrollment.as_ref().unwrap().state,
        StoredEnrollmentState::Revoked {
            client_id: id(40).try_into().unwrap(),
            reason: EnrollmentRevocationReason::Owner {}
        }
    );
    for record in records(&plan) {
        assert_eq!(
            record.origin,
            Origin::Person {
                person_id: person().as_str().to_owned(),
                permission_checked: "machine:revoke".to_owned()
            }
        );
        assert!(record.request_id.as_str().starts_with(&operation));
    }
    assert_refused(
        &decide_token(&next, NOW_MS + 1),
        MachineTokenRefusal::EnrollmentNotActive {},
    );
    let stale = EnrollmentFacts {
        enrollment: Some(approved(41, 1)),
        ..next.clone()
    };
    assert_refused(
        &decide_token(&stale, NOW_MS + 1),
        MachineTokenRefusal::Superseded {},
    );
    let fresh = EnrollmentFacts {
        enrollment: Some(approved(42, 2)),
        ..next
    };
    let activated = project(&fresh, &decide_token(&fresh, NOW_MS + 1));
    let aba = EnrollmentFacts {
        enrollment: Some(approved(41, 1)),
        ..activated
    };
    assert_refused(
        &decide_token(&aba, NOW_MS + 2),
        MachineTokenRefusal::Superseded {},
    );
    assert_eq!(
        revoke_machine_enrollment(
            &empty_facts(),
            &person(),
            &operation,
            "machine:revoke",
            time(NOW_MS),
            &CountingIds::new()
        )
        .unwrap(),
        Decided::unchanged(None)
    );
}

/// Every audit request id a decision writes: change records and allowance records.
fn audit_request_ids<T>(plan: &Decided<T>) -> std::collections::BTreeSet<String> {
    records(plan)
        .into_iter()
        .map(|record| record.request_id.as_str().to_owned())
        .chain(allowance_records(plan).map(|record| record.request_id.as_str().to_owned()))
        .collect()
}

#[test]
fn a_person_link_operation_id_cannot_take_an_audit_key_idle_expiry_uses() {
    use super::super::decision_support::IDLE_EXPIRY_SECONDS;
    use super::super::machine_token_decision::expire_current_if_idle;
    // Arrange: the person picks the enrollment's own id, which idle expiry keys
    // its records by, as their operation id. The machine has two allowances.
    let active = enrolled(40, 0, NOW_S);
    let facts = facts(active.clone(), Some(active), 1);
    let chosen = id(40);
    let revoke = |key: RevocationAuditKey| {
        revoke_machine_enrollment(
            &facts,
            &person(),
            &key.originating(),
            "machine:revoke",
            time(NOW_MS),
            &CountingIds::new(),
        )
        .unwrap()
    };
    let expiry = expire_current_if_idle(
        &facts,
        time(NOW_MS + IDLE_EXPIRY_SECONDS * 1000),
        &CountingIds::new(),
    )
    .unwrap()
    .unwrap();

    // Act
    let person_link = revoke(RevocationAuditKey::PersonLinkOperation(
        chosen.clone().try_into().unwrap(),
    ));
    let unscoped = revoke(RevocationAuditKey::SignedRequest(
        chosen.try_into().unwrap(),
    ));

    // Assert: scoped keys never meet expiry's; the same id unscoped would.
    let expired = audit_request_ids(&expiry);
    let scoped = audit_request_ids(&person_link);
    assert_eq!(
        scoped.len(),
        3,
        "one revoke record and one per allowance: {scoped:?}"
    );
    assert!(scoped.iter().all(|key| key.starts_with("personLink:")));
    assert!(scoped.is_disjoint(&expired), "{scoped:?} meets {expired:?}");
    assert!(
        !audit_request_ids(&unscoped).is_disjoint(&expired),
        "the control must collide, or this test cannot fail"
    );
}
