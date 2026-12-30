//! Central owns the change. Only the live link can supply its exact destination.
use central_link_protocol::{
    MacCall, MacLinkRpc, MachineChangeNoticeRequest, MachineChangeNoticeRpc,
    MachineChangeNoticeTarget, MachineChangeTopic,
};
use fleet_identity_protocol::{EnrollmentId, OrganizationId};
use fleet_rpc::Envelope;
use workspace_ids::{CentralSessionId, MachineId};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum MachineChangeTarget {
    Machine {
        organization_id: OrganizationId,
        machine_id: MachineId,
        enrollment_id: Option<EnrollmentId>,
    },
    OrganizationMachines {
        organization_id: OrganizationId,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CommittedMachineChangeNotice {
    pub target: MachineChangeTarget,
    pub topic: MachineChangeTopic,
}

impl CommittedMachineChangeNotice {
    pub fn for_wakes(
        organization: &OrganizationId,
        changes: Vec<fleet_contracts::WakeChange>,
    ) -> Vec<Self> {
        let mut notices = Vec::new();
        for change in changes {
            let topic = MachineChangeTopic::WakeChanged {
                wake_id: change.wake_id,
            };
            let machine = |machine_id| Self {
                target: MachineChangeTarget::Machine {
                    organization_id: organization.clone(),
                    machine_id,
                    enrollment_id: None,
                },
                topic: topic.clone(),
            };
            if let Some(creator) = change.creator_machine {
                if creator != change.target_machine {
                    notices.push(machine(creator));
                }
                notices.push(machine(change.target_machine));
            } else {
                notices.push(Self {
                    target: MachineChangeTarget::OrganizationMachines {
                        organization_id: organization.clone(),
                    },
                    topic,
                });
            }
        }
        notices
    }

    pub fn session_control(
        organization_id: OrganizationId,
        machine_id: MachineId,
        session_id: CentralSessionId,
    ) -> Self {
        Self {
            target: MachineChangeTarget::Machine {
                organization_id,
                machine_id,
                enrollment_id: None,
            },
            topic: MachineChangeTopic::SessionControlChanged {
                session_id: Some(session_id),
            },
        }
    }

    pub fn call_for(
        &self,
        organization: &OrganizationId,
        machine: &MachineId,
        enrollment: &EnrollmentId,
    ) -> Option<MacCall> {
        let matches = match &self.target {
            MachineChangeTarget::Machine {
                organization_id,
                machine_id,
                enrollment_id,
            } => {
                organization_id == organization
                    && machine_id == machine
                    && enrollment_id.as_ref().is_none_or(|id| id == enrollment)
            }
            MachineChangeTarget::OrganizationMachines { organization_id } => {
                organization_id == organization
            }
        };
        matches.then(|| {
            MachineChangeNoticeRpc::request(Envelope {
                target: MachineChangeNoticeTarget {
                    organization_id: organization.clone(),
                    machine_id: machine.clone(),
                    enrollment_id: enrollment.clone(),
                },
                body: MachineChangeNoticeRequest {
                    topic: self.topic.clone(),
                },
            })
        })
    }
}

#[cfg(test)]
#[path = "machine_change_notice_test.rs"]
mod tests;
