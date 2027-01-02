//! Organization-owner operations. The socket supplies the caller.
use fleet_identity_protocol::OrganizationId;
use fleet_rpc::Rpc;
use workspace_ids::AutomationId;
use workspace_model::{
    automation_timing::DeliveryId,
    s4a_wake_wire::{
        WakeCommandReply, WakeDeliveryFailureReason as Reason, WakeDeliveryState, WakeDeliveryView,
        WakeOperation, WakePageLimit,
    },
    s4b_schedule_wire::{OperationId, ScheduleCommandReply, ScheduleOperation, SchedulePageLimit},
};

// The automation service records use JSON Schema, without the person export's Specta derive.
macro_rules! automation_record {
    ($name:ident { $( $(#[$attr:meta])* $field:ident: $ty:ty ),* $(,)? }) => {
        #[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, schemars::JsonSchema)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        pub struct $name {
            $($(#[$attr])* pub $field: $ty),*
        }
        impl<'de> serde::Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
                #[derive(serde::Deserialize)]
                #[serde(rename_all = "camelCase", deny_unknown_fields)]
                struct Fields { $($(#[$attr])* $field: $ty),* }
                let Fields { $($field),* } = crate::link_typed_calls::named_map(input)?;
                Ok(Self { $($field),* })
            }
        }
    }
}

automation_record!(PersonListSchedules {
    #[serde(default)]
    limit: SchedulePageLimit,
    after_schedule_id: Option<AutomationId>,
});
automation_record!(PersonScheduleChange {
    operation_id: OperationId,
    schedule_id: AutomationId,
});
automation_record!(PersonListRetiredWakes {
    #[serde(default)]
    limit: WakePageLimit,
    after_delivery_id: Option<DeliveryId>,
});
automation_record!(PersonRetiredWakesPage {
    deliveries: Vec<WakeDeliveryView>,
    next_after_delivery_id: Option<DeliveryId>,
    unreadable_records: u32,
});
automation_record!(PersonWakeDeliveryChange {
    operation_id: OperationId,
    delivery_id: DeliveryId,
});

impl PersonListSchedules {
    #[must_use]
    pub fn operation(&self) -> ScheduleOperation {
        ScheduleOperation::List {
            target: None,
            creator: None,
            state: None,
            limit: self.limit,
            after_schedule_id: self.after_schedule_id.clone(),
        }
    }
}

impl PersonScheduleChange {
    #[must_use]
    pub fn disable(&self) -> ScheduleOperation {
        ScheduleOperation::Disable {
            operation_id: self.operation_id.clone(),
            schedule_id: self.schedule_id.clone(),
        }
    }

    #[must_use]
    pub fn enable(&self) -> ScheduleOperation {
        ScheduleOperation::Enable {
            operation_id: self.operation_id.clone(),
            schedule_id: self.schedule_id.clone(),
        }
    }
}

impl PersonWakeDeliveryChange {
    #[must_use]
    pub fn retry(&self) -> WakeOperation {
        WakeOperation::RetryDelivery {
            operation_id: self.operation_id.clone(),
            delivery_id: self.delivery_id.clone(),
        }
    }

    #[must_use]
    pub fn discard(&self) -> WakeOperation {
        WakeOperation::DiscardDelivery {
            operation_id: self.operation_id.clone(),
            delivery_id: self.delivery_id.clone(),
        }
    }
}

impl PersonRetiredWakesPage {
    #[must_use]
    pub fn answers(&self, request: &PersonListRetiredWakes) -> bool {
        if self.deliveries.len() > usize::from(request.limit.get()) {
            return false;
        }
        let mut previous = request.after_delivery_id.as_ref();
        for row in &self.deliveries {
            if row.state != WakeDeliveryState::NotDelivered
                || !matches!(
                    row.failure_reason,
                    Some(Reason::MachineNotConnected | Reason::RetryableRefusal)
                )
                || previous.is_some_and(|id| id >= &row.delivery_id)
            {
                return false;
            }
            previous = Some(&row.delivery_id);
        }
        self.next_after_delivery_id.as_ref().is_none_or(|next| {
            self.deliveries
                .last()
                .is_some_and(|row| &row.delivery_id == next)
        })
    }
}

#[cfg(test)]
#[path = "person_automation_test.rs"]
mod tests;

pub struct PersonListSchedulesRpc;
impl Rpc for PersonListSchedulesRpc {
    type Target = OrganizationId;
    type Request = PersonListSchedules;
    type Reply = ScheduleCommandReply;
}

pub struct PersonDisableScheduleRpc;
impl Rpc for PersonDisableScheduleRpc {
    type Target = OrganizationId;
    type Request = PersonScheduleChange;
    type Reply = ScheduleCommandReply;
}

pub struct PersonManageScheduleRpc;
impl Rpc for PersonManageScheduleRpc {
    type Target = OrganizationId;
    type Request = PersonScheduleManagement;
    type Reply = ScheduleCommandReply;
}
pub struct PersonEnableScheduleRpc;
impl Rpc for PersonEnableScheduleRpc {
    type Target = OrganizationId;
    type Request = PersonScheduleChange;
    type Reply = ScheduleCommandReply;
}

pub struct PersonListRetiredWakesRpc;
impl Rpc for PersonListRetiredWakesRpc {
    type Target = OrganizationId;
    type Request = PersonListRetiredWakes;
    type Reply = PersonRetiredWakesPage;
}

pub struct PersonRetryWakeDeliveryRpc;
impl Rpc for PersonRetryWakeDeliveryRpc {
    type Target = OrganizationId;
    type Request = PersonWakeDeliveryChange;
    type Reply = WakeCommandReply;
}

pub struct PersonDiscardWakeDeliveryRpc;
impl Rpc for PersonDiscardWakeDeliveryRpc {
    type Target = OrganizationId;
    type Request = PersonWakeDeliveryChange;
    type Reply = WakeCommandReply;
}

#[derive(
    Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum PersonScheduleManagement {
    Export {
        schedule_id: AutomationId,
    },
    Import {
        operation_id: OperationId,
        target: workspace_ids::SessionRef,
        jsonl: String,
    },
    UpdateTiming {
        operation_id: OperationId,
        schedule_id: AutomationId,
        timing: workspace_model::automation_timing::TimingRule,
        ends_at: workspace_model::s4b_schedule_wire::ScheduleEnd,
    },
}
impl PersonScheduleManagement {
    pub fn operation(&self) -> ScheduleOperation {
        match self.clone() {
            Self::Export { schedule_id } => ScheduleOperation::Export { schedule_id },
            Self::Import {
                operation_id,
                target,
                jsonl,
            } => ScheduleOperation::Import {
                operation_id,
                target,
                jsonl,
            },
            Self::UpdateTiming {
                operation_id,
                schedule_id,
                timing,
                ends_at,
            } => ScheduleOperation::UpdateTiming {
                operation_id,
                schedule_id,
                timing,
                ends_at,
            },
        }
    }
}
