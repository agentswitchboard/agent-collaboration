//! Organization-wide maintenance of schedules and retired deliveries. The same
//! owner witness as remote create is required even for rows without a workspace.
use super::{PersonLinkReply, person_call_reply};
use crate::{
    CentralCallDispatch, WorkspaceRuntime, person_event::PersonEvent,
    s4a_wake_composition::EngineIds,
};
use central_engine_model::{Context, EngineTime};
use central_link_protocol::{
    CentralLinkRpc, CorrelationId, LinkCallRefusal, TypedCallResult,
    person_link_rpc::{
        PersonDisableScheduleRpc, PersonDiscardWakeDeliveryRpc, PersonEnableScheduleRpc,
        PersonListRetiredWakesRpc, PersonListSchedulesRpc, PersonManageScheduleRpc,
        PersonRetiredWakesPage, PersonRetryWakeDeliveryRpc,
    },
    schedule_rpc::{ScheduleCommandRpc, ScheduleReplyExpectation},
    wake_rpc::WakeReplyExpectation,
};
use central_person_link::{PersonAutomationCall as Call, PersonClientType, PersonSocketAttachment};
use central_storage::StoreFailure;
use fleet_approvals::ApprovalStoreTransaction;
use fleet_identity_protocol::OrganizationId;
use fleet_rpc::{CorrelatedRpc, Envelope};
use fleet_runtime_ports::{CentralStore, Clock, IdSource, WorkspaceStores};
use fleet_schedules::{ScheduleActor, ScheduleRecipientAdmission, ScheduleService};
use fleet_signin::{
    FleetPermission,
    authorization_floor_store::{
        decode_organization_floor, decode_person_floor, organization_floor_statement,
        person_floor_statement,
    },
};
use fleet_wakes::{S4aWakeService, WakeCaller, WakeRecipientLookup};
use sqlx_core::{
    arguments::IntoArguments, column::ColumnIndex, database::Database, decode::Decode,
    encode::Encode, types::Type,
};

enum OwnerOperation {
    Schedule(
        workspace_model::s4b_schedule_wire::ScheduleOperation,
        fn(
            Envelope<OrganizationId, workspace_model::s4b_schedule_wire::ScheduleCommandReply>,
        ) -> central_link_protocol::CentralCallReply,
    ),
    Retired(central_link_protocol::person_link_rpc::PersonListRetiredWakes),
    Wake(
        workspace_model::s4a_wake_wire::WakeOperation,
        fn(
            Envelope<OrganizationId, workspace_model::s4a_wake_wire::WakeCommandReply>,
        ) -> central_link_protocol::CentralCallReply,
    ),
}

impl From<Call> for OwnerOperation {
    fn from(call: Call) -> Self {
        match call {
            Call::ListSchedules(request) => {
                Self::Schedule(request.operation(), PersonListSchedulesRpc::reply)
            }
            Call::DisableSchedule(request) => {
                Self::Schedule(request.disable(), PersonDisableScheduleRpc::reply)
            }
            Call::ManageSchedule(request) => {
                Self::Schedule(request.operation(), PersonManageScheduleRpc::reply)
            }
            Call::EnableSchedule(request) => {
                Self::Schedule(request.enable(), PersonEnableScheduleRpc::reply)
            }
            Call::ListRetiredWakes(request) => Self::Retired(request),
            Call::RetryWakeDelivery(request) => {
                Self::Wake(request.retry(), PersonRetryWakeDeliveryRpc::reply)
            }
            Call::DiscardWakeDelivery(request) => {
                Self::Wake(request.discard(), PersonDiscardWakeDeliveryRpc::reply)
            }
        }
    }
}

pub struct AdmittedPersonAutomation {
    connection: PersonSocketAttachment,
    call: Call,
}

fn denied() -> TypedCallResult<central_link_protocol::CentralCallReply> {
    TypedCallResult::Refused {
        reason: LinkCallRefusal::NotPermitted,
    }
}

impl<Host: CentralStore, Stores: WorkspaceStores> WorkspaceRuntime<Host, Stores> {
    pub(super) async fn handle_person_automation(
        &self,
        completed: &mut PersonEvent,
        connection: &PersonSocketAttachment,
        correlation: CorrelationId,
        call: Call,
    ) -> Result<PersonLinkReply, StoreFailure> {
        if self.current_person_link_floors(connection).await?.is_none() {
            return Ok(PersonLinkReply::Reconnect);
        }
        if connection.client_type() == PersonClientType::TuiGateway
            || !connection.permits(FleetPermission::JoinAnyWorkspace)
        {
            return Ok(person_call_reply(correlation, denied()));
        }
        let is_write = call.is_write();
        let dispatch = self
            .link_call_dispatcher
            .as_deref()
            .ok_or(StoreFailure::Unavailable)?;
        let result = dispatch
            .dispatch_person_automation(AdmittedPersonAutomation {
                connection: connection.clone(),
                call,
            })
            .await?;
        completed.committed = is_write && matches!(&result, TypedCallResult::Answered { .. });
        if self.current_person_link_floors(connection).await?.is_none() {
            return Ok(PersonLinkReply::Reconnect);
        }
        Ok(person_call_reply(correlation, result))
    }
}

impl AdmittedPersonAutomation {
    #[must_use]
    pub fn organization(&self) -> &OrganizationId {
        self.connection.organization()
    }

    #[must_use]
    pub fn is_write(&self) -> bool {
        self.call.is_write()
    }

    // The socket can outlive a change in either floor while waiting for the loan.
    async fn still_current(
        &self,
        tx: &mut impl ApprovalStoreTransaction,
    ) -> Result<bool, StoreFailure> {
        if tx.organization_id() != self.organization() {
            return Ok(false);
        }
        let org = self.organization().as_str();
        let person = self.connection.person().as_str();
        let org_rows = tx
            .read_approval_statement(organization_floor_statement(org))
            .await?;
        let person_rows = tx
            .read_approval_statement(person_floor_statement(org, person))
            .await?;
        Ok(decode_organization_floor(&org_rows, org)?
            .zip(decode_person_floor(&person_rows, org, person)?)
            .is_some_and(|(organization, person)| {
                self.connection.still_matches(&organization, &person)
            }))
    }

    pub async fn apply<T: ApprovalStoreTransaction>(
        self,
        tx: &mut T,
        clock: &dyn Clock,
        ids: &dyn IdSource,
        schedule_recipient: ScheduleRecipientAdmission<T>,
        wake_recipient: WakeRecipientLookup<T>,
    ) -> CentralCallDispatch
    where
        <T::Database as Database>::Arguments: IntoArguments<T::Database>,
        String:
            Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
        Option<String>:
            Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
        i64: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
        Option<i64>:
            Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
        for<'r> &'r str: ColumnIndex<<T::Database as Database>::Row>,
    {
        if !self.still_current(tx).await? {
            return Ok(denied());
        }
        let sampled = clock.now().unix_millis();
        if !self.connection.is_current(sampled) {
            return Ok(denied());
        }
        let now = EngineTime::from_timestamp_millis(sampled).ok_or(StoreFailure::Unavailable)?;
        let mut engine_ids = EngineIds(ids);
        let mut context = Context {
            now,
            ids: &mut engine_ids,
        };
        let target = self.organization().clone();
        let person_id = self.connection.person().clone();
        let reply = match OwnerOperation::from(self.call) {
            OwnerOperation::Schedule(operation, wrap) => {
                let Some(reply) = ScheduleService::new(tx)
                    .execute(
                        &ScheduleActor::Owner { person_id },
                        &operation,
                        &mut context,
                        schedule_recipient,
                    )
                    .await?
                else {
                    return Ok(denied());
                };
                let checked = ScheduleReplyExpectation::from_operation(&operation)
                    .check(reply)
                    .map_err(|_| StoreFailure::AnswerLost)?;
                wrap(Envelope {
                    target,
                    body: ScheduleCommandRpc::into_wire(checked),
                })
            }
            OwnerOperation::Retired(request) => {
                let (deliveries, next_after_delivery_id, unreadable_records) =
                    S4aWakeService::in_transaction(tx)
                        .list_retired_deliveries(
                            &WakeCaller::Owner { person_id },
                            request.limit,
                            request.after_delivery_id.as_ref(),
                        )
                        .await?;
                let body = PersonRetiredWakesPage {
                    deliveries,
                    next_after_delivery_id,
                    unreadable_records,
                };
                if !body.answers(&request) {
                    return Err(StoreFailure::Unavailable);
                }
                PersonListRetiredWakesRpc::reply(Envelope { target, body })
            }
            OwnerOperation::Wake(operation, wrap) => {
                let expected = WakeReplyExpectation::from_operation(&operation);
                let reply = S4aWakeService::in_transaction(tx)
                    .execute(
                        &WakeCaller::Owner { person_id },
                        operation,
                        &mut context,
                        wake_recipient,
                    )
                    .await?;
                let checked = expected
                    .check(reply)
                    .map_err(|_| StoreFailure::AnswerLost)?;
                wrap(Envelope {
                    target,
                    body: checked.into_wire(),
                })
            }
        };
        Ok(TypedCallResult::Answered { reply })
    }
}
