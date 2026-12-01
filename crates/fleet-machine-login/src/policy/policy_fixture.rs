//! Pure fact/plan fixtures; these do not emulate or prove a database commit.
use super::{
    AllowanceInputs, CurrentEnrollment, Decided, DecisionTime, EnrollmentChange, EnrollmentFacts,
    MachineRow, MachineState, StoredAllowance, StoredAllowanceState, StoredEnrollment,
    StoredEnrollmentState, decide_machine_token,
};
use fleet_contracts::{
    DecideDeviceLogin, DecideMachineToken, EnrollPermission, MachineTokenDecision,
    MachineTokenRefusal, PersonId,
};
use fleet_identity_protocol::{EnrollmentId, OrganizationId, UnixSeconds};
use fleet_runtime_ports::IdSource;
use message_board::{MachineLabel, WorkspaceId};
use std::sync::atomic::{AtomicU64, Ordering};
use uuid::Uuid;
use workspace_ids::MachineId;

pub(super) const NOW_MS: i64 = 1_800_000_000_123;
pub(super) const NOW_S: i64 = NOW_MS / 1000;
pub(super) fn id(suffix: u64) -> String {
    format!("018f1111-2222-7000-8000-{suffix:012x}")
}
pub(super) fn machine_id() -> MachineId {
    id(10).try_into().unwrap()
}
pub(super) fn workspace(suffix: u64) -> WorkspaceId {
    id(suffix).try_into().unwrap()
}
pub(super) fn person() -> PersonId {
    id(20).try_into().unwrap()
}
pub(super) fn label(value: &str) -> MachineLabel {
    value.to_owned().try_into().unwrap()
}
pub(super) fn time(now_ms: i64) -> DecisionTime {
    DecisionTime { now_ms }
}

pub(super) struct CountingIds(AtomicU64);
impl CountingIds {
    pub(super) fn new() -> Self {
        Self(AtomicU64::new(1000))
    }
    pub(super) fn minted(&self) -> u64 {
        self.0.load(Ordering::SeqCst) - 1000
    }
}
impl IdSource for CountingIds {
    fn new_id(&self) -> uuid::Uuid {
        Uuid::parse_str(&id(self.0.fetch_add(1, Ordering::SeqCst))).unwrap()
    }
}

pub(super) fn empty_facts() -> EnrollmentFacts {
    EnrollmentFacts {
        organization_id: OrganizationId::try_from(id(1)).unwrap(),
        organization_has_enrollment: false,
        prior_approval: None,
        enrollment: None,
        machine: None,
        current: None,
        allowances: AllowanceInputs::Selected(
            [(workspace(50), None), (workspace(51), None)].into(),
        ),
        superseded_client: None,
        unavailable_workspaces: Vec::new(),
        // No machine row yet, so no active allowances.
        active_allowances: Some(0),
    }
}
pub(super) fn approval() -> DecideDeviceLogin {
    DecideDeviceLogin {
        organization_id: empty_facts().organization_id,
        approver: person(),
        permission_checked: EnrollPermission::MachineEnroll,
        request_id: id(30).try_into().unwrap(),
        machine_id: machine_id(),
        label: label("original"),
        allowed_workspaces: vec![workspace(50), workspace(51)].try_into().unwrap(),
        approver_second_factor_at: None,
        code_expires_at: UnixSeconds(NOW_S + 600),
    }
}
pub(super) fn machine(generation: u64) -> MachineRow {
    MachineRow {
        machine_id: machine_id(),
        label: label("original"),
        generation: generation.try_into().unwrap(),
        state: MachineState::Revoked,
    }
}
pub(super) fn approved(suffix: u64, generation: u64) -> StoredEnrollment {
    StoredEnrollment {
        id: EnrollmentId::try_from(id(suffix)).unwrap(),
        machine_id: machine_id(),
        request_id: id(suffix + 100).try_into().unwrap(),
        approved_by: person(),
        label: label("original"),
        allowed_workspaces: vec![workspace(50), workspace(51)].try_into().unwrap(),
        base_generation: generation.try_into().unwrap(),
        approved_at_ms: NOW_MS - 60_000,
        code_expires_at: UnixSeconds(NOW_S + 600),
        state: StoredEnrollmentState::Approved,
        ended_at_ms: None,
    }
}
pub(super) fn enrolled(suffix: u64, generation: u64, last_grant: i64) -> StoredEnrollment {
    StoredEnrollment {
        state: StoredEnrollmentState::Enrolled {
            client_id: id(suffix).try_into().unwrap(),
            last_grant_at: UnixSeconds(last_grant),
        },
        ..approved(suffix, generation)
    }
}
pub(super) fn facts(
    candidate: StoredEnrollment,
    active: Option<StoredEnrollment>,
    generation: u64,
) -> EnrollmentFacts {
    let mut machine = machine(generation);
    if active.is_some() {
        machine.state = MachineState::Enrolled;
    }
    EnrollmentFacts {
        organization_has_enrollment: true,
        enrollment: Some(candidate),
        machine: Some(machine.clone()),
        current: CurrentEnrollment::checked(Some(&machine), active).unwrap(),
        allowances: AllowanceInputs::Ending(
            [
                (workspace(50), allowance(50, StoredAllowanceState::Active)),
                (workspace(51), allowance(51, StoredAllowanceState::Active)),
            ]
            .into(),
        ),
        ..empty_facts()
    }
}
pub(super) fn token(enrollment: &StoredEnrollment) -> DecideMachineToken {
    DecideMachineToken {
        organization_id: empty_facts().organization_id,
        enrollment_id: enrollment.id.clone(),
        client_id: enrollment.id.as_str().to_owned().try_into().unwrap(),
    }
}
pub(super) fn decide_token(facts: &EnrollmentFacts, now_ms: i64) -> Decided<MachineTokenDecision> {
    decide_machine_token(
        &token(facts.enrollment.as_ref().unwrap()),
        facts,
        time(now_ms),
        &CountingIds::new(),
    )
    .unwrap()
}
pub(super) fn assert_refused(plan: &Decided<MachineTokenDecision>, reason: MachineTokenRefusal) {
    assert_eq!(plan.answer, MachineTokenDecision::Refuse { reason });
    assert!(plan.changes.is_empty());
    assert_eq!(plan.written_at_ms, None);
}
pub(super) fn records<T>(
    plan: &Decided<T>,
) -> Vec<&fleet_signin::organization_change::OrganizationChangeRecord> {
    plan.changes
        .iter()
        .filter_map(|change| match change {
            EnrollmentChange::Record(record) => Some(record),
            _ => None,
        })
        .collect()
}

pub(super) fn allowance_records<T>(
    plan: &Decided<T>,
) -> impl Iterator<Item = &fleet_signin::organization_change::MachineAllowanceChange> {
    plan.changes.iter().filter_map(|change| match change {
        EnrollmentChange::RecordAllowance { record, .. } => Some(record),
        _ => None,
    })
}

/// Project a decision's facts for the next pure-policy invocation only.
pub(super) fn project<T>(facts: &EnrollmentFacts, plan: &Decided<T>) -> EnrollmentFacts {
    let mut next = facts.clone();
    let mut active = facts
        .current
        .as_ref()
        .map(|current| current.enrollment().clone());
    for change in &plan.changes {
        match change {
            EnrollmentChange::PutMachine(machine) => next.machine = Some(machine.clone()),
            EnrollmentChange::InsertEnrollment(row) | EnrollmentChange::ReplaceEnrollment(row) => {
                if matches!(
                    row.state,
                    StoredEnrollmentState::Revoked {
                        reason: fleet_contracts::EnrollmentRevocationReason::Superseded {},
                        ..
                    }
                ) {
                    next.superseded_client = row.ended_client();
                }
                if next
                    .enrollment
                    .as_ref()
                    .is_some_and(|candidate| candidate.id == row.id)
                {
                    next.enrollment = Some(row.clone());
                }
                if matches!(row.state, StoredEnrollmentState::Enrolled { .. }) {
                    active = Some(row.clone());
                } else if active.as_ref().is_some_and(|active| active.id == row.id) {
                    active = None;
                }
            }
            EnrollmentChange::RecordAllowance { record, effect } => {
                if let AllowanceInputs::Ending(pairs) = &mut next.allowances {
                    use super::AllowanceEffect;
                    let workspace_id: WorkspaceId =
                        record.workspace_id.as_str().to_owned().try_into().unwrap();
                    let (id, state) = match effect {
                        AllowanceEffect::Insert => (record.id, StoredAllowanceState::Active),
                        AllowanceEffect::Reactivate(id) => (*id, StoredAllowanceState::Active),
                        AllowanceEffect::Withdraw(id) => (*id, StoredAllowanceState::Withdrawn),
                    };
                    pairs.insert(
                        workspace_id.clone(),
                        StoredAllowance {
                            id,
                            workspace_id,
                            state,
                            updated_at_ms: record.created_at_millis.0,
                        },
                    );
                }
            }
            EnrollmentChange::Record(_)
            | EnrollmentChange::RecordUnchangedAllowance(_)
            | EnrollmentChange::GuardAllowanceRoom { .. } => {}
        }
    }
    next.current = CurrentEnrollment::checked(next.machine.as_ref(), active).unwrap();
    next
}

pub(super) fn allowance(suffix: u64, state: StoredAllowanceState) -> StoredAllowance {
    StoredAllowance {
        id: Uuid::parse_str(&id(suffix + 100)).unwrap(),
        workspace_id: workspace(suffix),
        state,
        updated_at_ms: ALLOWANCE_UPDATED_AT_MS,
    }
}

/// The stored time every fixture allowance last changed state at.
pub(super) const ALLOWANCE_UPDATED_AT_MS: i64 = 1_700_000_000_000;

pub(super) fn active_workspaces(facts: &EnrollmentFacts) -> Vec<WorkspaceId> {
    let AllowanceInputs::Ending(pairs) = &facts.allowances else {
        panic!("expected stored allowances");
    };
    pairs
        .values()
        .filter(|pair| pair.state == StoredAllowanceState::Active)
        .map(|pair| pair.workspace_id.clone())
        .collect()
}
